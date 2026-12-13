//! An item's documents, their versions and the blocks of each version. Every row is written once and never changed,
//! so publishing never touches an existing row (architecture.md, Data model). Rows are never deleted, except an image
//! no version of its item names, which the operator's command removes (architecture.md, Principles §4).

use domain::comment::CommentBody;
use domain::document::{
    Block, BlockKey, BlockKind, Document, DocumentComment, DocumentCommentNumber, DocumentNumber, DocumentVersion,
    VersionNumber,
};
use domain::document_image::{ImageAddress, ImageType};
use domain::item::Title;
use domain::{DocumentCommentId, DocumentId, DocumentVersionId, ItemId, RunId, Timestamp, UserId};
use sea_orm::sea_query::{Expr, OnConflict};
use sea_orm::{
    ActiveValue::Set, ColumnTrait, ConnectionTrait, DatabaseBackend, EntityTrait, FromQueryResult, JoinType,
    QueryFilter, QueryOrder, QuerySelect,
};

use crate::StoreError;
use crate::codes::{RowReader, id_to_db};
use crate::entities::{document_blocks, document_comments, document_images, document_versions, item_documents};

const DOCUMENTS: &str = "item_documents";
const VERSIONS: &str = "document_versions";
const BLOCKS: &str = "document_blocks";
const COMMENTS: &str = "document_comments";
const IMAGES: &str = "document_images";

/// Rows per statement when inserting blocks: well under the bind-parameter limit of SQLite at 6 columns a row.
const BLOCK_CHUNK: usize = 500;

/// Inserts a new document.
pub async fn insert_document(db: &impl ConnectionTrait, document: &Document) -> Result<(), StoreError> {
    let id = id_to_db(document.id.as_uuid());
    let number = number_to_db(DOCUMENTS, &id, document.number.get())?;
    item_documents::Entity::insert(item_documents::ActiveModel {
        id: Set(id),
        item_id: Set(id_to_db(document.item_id.as_uuid())),
        number: Set(number),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

/// Inserts a new version of a document with its `source` and the `blocks` the source was split into.
pub async fn insert_version(
    db: &impl ConnectionTrait,
    version: &DocumentVersion,
    source: &str,
    blocks: &[Block],
) -> Result<(), StoreError> {
    let id = id_to_db(version.id.as_uuid());
    let number = number_to_db(VERSIONS, &id, version.number.get())?;
    document_versions::Entity::insert(document_versions::ActiveModel {
        id: Set(id.clone()),
        document_id: Set(id_to_db(version.document_id.as_uuid())),
        number: Set(number),
        title: Set(version.title.as_str().to_owned()),
        source: Set(source.to_owned()),
        created_by: Set(id_to_db(version.created_by.as_uuid())),
        created_at: Set(version.created_at.as_millis()),
        run_id: Set(version.run_id.map(|run| id_to_db(run.as_uuid()))),
    })
    .exec_without_returning(db)
    .await?;
    let rows = blocks
        .iter()
        .map(|block| block_to_row(&id, block))
        .collect::<Result<Vec<_>, _>>()?;
    for chunk in rows.chunks(BLOCK_CHUNK) {
        document_blocks::Entity::insert_many(chunk.to_vec())
            .exec_without_returning(db)
            .await?;
    }
    Ok(())
}

/// The document of `item_id` with `number`, if it has one.
pub async fn find_document(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    number: DocumentNumber,
) -> Result<Option<Document>, StoreError> {
    // A number that doesn't fit the column can't be stored, so there is no such document.
    let Ok(number) = i32::try_from(number.get()) else {
        return Ok(None);
    };
    item_documents::Entity::find()
        .filter(item_documents::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(item_documents::Column::Number.eq(number))
        .one(db)
        .await?
        .map(to_document)
        .transpose()
}

/// The documents of `item_id` in number order.
pub async fn list_documents(db: &impl ConnectionTrait, item_id: ItemId) -> Result<Vec<Document>, StoreError> {
    read_documents(db, item_id, false).await
}

/// The documents of `item_id` in number order, read with a locking read (`FOR SHARE` on MySQL and Postgres), which
/// sees the latest committed rows rather than the transaction's snapshot. Publishing calls it after
/// [`crate::heaps::lock_heap`], as adding a comment does with [`crate::comments::list_comments_locking`], so two
/// racing publishes can't pick the same number.
pub async fn list_documents_locking(db: &impl ConnectionTrait, item_id: ItemId) -> Result<Vec<Document>, StoreError> {
    read_documents(db, item_id, true).await
}

async fn read_documents(db: &impl ConnectionTrait, item_id: ItemId, lock: bool) -> Result<Vec<Document>, StoreError> {
    let query = item_documents::Entity::find()
        .filter(item_documents::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .order_by_asc(item_documents::Column::Number);
    let rows = crate::items::shared_if(query, lock).all(db).await?;
    rows.into_iter().map(to_document).collect()
}

/// The numbers of the versions of `document_id`, in no particular order, with a locking read, as
/// [`list_documents_locking`] reads. Only the numbers: a version's source can be large.
pub async fn list_version_numbers_locking(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
) -> Result<Vec<VersionNumber>, StoreError> {
    let query = document_versions::Entity::find()
        .select_only()
        .column(document_versions::Column::Number)
        .filter(document_versions::Column::DocumentId.eq(id_to_db(document_id.as_uuid())));
    let numbers = crate::items::shared_if(query, true).into_tuple::<i32>().all(db).await?;
    numbers
        .into_iter()
        .map(|raw| {
            u32::try_from(raw)
                .ok()
                .and_then(VersionNumber::new)
                .ok_or_else(|| StoreError::corrupt(VERSIONS, "numbers", format!("number {raw} is not positive")))
        })
        .collect()
}

/// A version row without its source.
#[derive(FromQueryResult)]
struct VersionHeader {
    id: String,
    document_id: String,
    number: i32,
    title: String,
    created_by: String,
    created_at: i64,
    run_id: Option<String>,
}

/// The versions of every document of `item_id` without their sources, by document and then number.
pub async fn list_versions_in_item(
    db: &impl ConnectionTrait,
    item_id: ItemId,
) -> Result<Vec<DocumentVersion>, StoreError> {
    let query = version_headers()
        .join(
            JoinType::InnerJoin,
            document_versions::Entity::belongs_to(item_documents::Entity)
                .from(document_versions::Column::DocumentId)
                .to(item_documents::Column::Id)
                .into(),
        )
        .filter(item_documents::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .order_by_asc(item_documents::Column::Number);
    read_headers(db, query).await
}

/// The versions of `document_id` without their sources, in number order.
pub async fn list_versions(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
) -> Result<Vec<DocumentVersion>, StoreError> {
    let query = version_headers().filter(document_versions::Column::DocumentId.eq(id_to_db(document_id.as_uuid())));
    read_headers(db, query).await
}

/// [`list_versions`] with a locking read, as [`list_version_numbers_locking`] reads: on MySQL a plain read inside a
/// transaction sees the snapshot of its first read, not a version published while it waited for the lock.
pub async fn list_versions_locking(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
) -> Result<Vec<DocumentVersion>, StoreError> {
    let query = version_headers().filter(document_versions::Column::DocumentId.eq(id_to_db(document_id.as_uuid())));
    read_headers_in(db, query, true).await
}

fn version_headers() -> sea_orm::Select<document_versions::Entity> {
    document_versions::Entity::find().select_only().columns([
        document_versions::Column::Id,
        document_versions::Column::DocumentId,
        document_versions::Column::Number,
        document_versions::Column::Title,
        document_versions::Column::CreatedBy,
        document_versions::Column::CreatedAt,
        document_versions::Column::RunId,
    ])
}

async fn read_headers(
    db: &impl ConnectionTrait,
    query: sea_orm::Select<document_versions::Entity>,
) -> Result<Vec<DocumentVersion>, StoreError> {
    read_headers_in(db, query, false).await
}

async fn read_headers_in(
    db: &impl ConnectionTrait,
    query: sea_orm::Select<document_versions::Entity>,
    lock: bool,
) -> Result<Vec<DocumentVersion>, StoreError> {
    let rows = crate::items::shared_if(query.order_by_asc(document_versions::Column::Number), lock)
        .into_model::<VersionHeader>()
        .all(db)
        .await?;
    rows.into_iter().map(to_version).collect()
}

/// The source of a version, exactly as it was published. `None` if there is no such version.
pub async fn find_source(
    db: &impl ConnectionTrait,
    version_id: DocumentVersionId,
) -> Result<Option<String>, StoreError> {
    let source = document_versions::Entity::find_by_id(id_to_db(version_id.as_uuid()))
        .select_only()
        .column(document_versions::Column::Source)
        .into_tuple::<String>()
        .one(db)
        .await?;
    Ok(source)
}

/// The blocks of a version in source order.
pub async fn list_blocks(db: &impl ConnectionTrait, version_id: DocumentVersionId) -> Result<Vec<Block>, StoreError> {
    let rows = document_blocks::Entity::find()
        .filter(document_blocks::Column::VersionId.eq(id_to_db(version_id.as_uuid())))
        .order_by_asc(document_blocks::Column::Place)
        .all(db)
        .await?;
    rows.into_iter().map(to_block).collect()
}

fn number_to_db(table: &'static str, id: &str, number: u32) -> Result<i32, StoreError> {
    i32::try_from(number).map_err(|_| StoreError::corrupt(table, id, "number overflow"))
}

fn block_to_row(version_id: &str, block: &Block) -> Result<document_blocks::ActiveModel, StoreError> {
    let offset =
        |value: usize| i32::try_from(value).map_err(|_| StoreError::corrupt(BLOCKS, version_id, "offset overflow"));
    Ok(document_blocks::ActiveModel {
        version_id: Set(version_id.to_owned()),
        place: Set(number_to_db(BLOCKS, version_id, block.place)?),
        kind: Set(block.kind.code().to_owned()),
        start_offset: Set(offset(block.start)?),
        end_offset: Set(offset(block.end)?),
        key: Set(block.key.as_str().to_owned()),
    })
}

fn to_document(row: item_documents::Model) -> Result<Document, StoreError> {
    let read = RowReader {
        table: DOCUMENTS,
        id: &row.id,
    };
    let number = u32::try_from(row.number)
        .ok()
        .and_then(DocumentNumber::new)
        .ok_or_else(|| read.corrupt(format!("number {} is not positive", row.number)))?;
    Ok(Document {
        id: DocumentId::from_uuid(read.uuid(&row.id)?),
        item_id: ItemId::from_uuid(read.uuid(&row.item_id)?),
        number,
    })
}

fn to_version(row: VersionHeader) -> Result<DocumentVersion, StoreError> {
    let read = RowReader {
        table: VERSIONS,
        id: &row.id,
    };
    let number = u32::try_from(row.number)
        .ok()
        .and_then(VersionNumber::new)
        .ok_or_else(|| read.corrupt(format!("number {} is not positive", row.number)))?;
    Ok(DocumentVersion {
        id: DocumentVersionId::from_uuid(read.uuid(&row.id)?),
        document_id: DocumentId::from_uuid(read.uuid(&row.document_id)?),
        number,
        title: Title::parse(&row.title).map_err(|error| read.corrupt(format!("title: {error}")))?,
        created_by: UserId::from_uuid(read.uuid(&row.created_by)?),
        created_at: read.timestamp(row.created_at)?,
        run_id: row
            .run_id
            .as_deref()
            .map(|raw| read.uuid(raw).map(RunId::from_uuid))
            .transpose()?,
    })
}

fn to_block(row: document_blocks::Model) -> Result<Block, StoreError> {
    let read = RowReader {
        table: BLOCKS,
        id: &row.version_id,
    };
    let offset = |value: i32| usize::try_from(value).map_err(|_| read.corrupt(format!("offset {value} is negative")));
    Ok(Block {
        place: u32::try_from(row.place).map_err(|_| read.corrupt(format!("place {} is negative", row.place)))?,
        kind: BlockKind::from_code(&row.kind).ok_or_else(|| read.corrupt(format!("unknown kind {:?}", row.kind)))?,
        start: offset(row.start_offset)?,
        end: offset(row.end_offset)?,
        key: BlockKey::new(row.key),
    })
}

/// Inserts a new comment on a document.
pub async fn insert_document_comment(db: &impl ConnectionTrait, comment: &DocumentComment) -> Result<(), StoreError> {
    let id = id_to_db(comment.id.as_uuid());
    let reply_to = comment
        .reply_to
        .map(|number| number_to_db(COMMENTS, &id, number.get()))
        .transpose()?;
    document_comments::Entity::insert(document_comments::ActiveModel {
        number: Set(number_to_db(COMMENTS, &id, comment.number.get())?),
        id: Set(id),
        document_id: Set(id_to_db(comment.document_id.as_uuid())),
        version_id: Set(id_to_db(comment.version_id.as_uuid())),
        block_key: Set(comment.block.as_ref().map(|block| block.as_str().to_owned())),
        reply_to: Set(reply_to),
        body: Set(comment.body.as_str().to_owned()),
        created_by: Set(id_to_db(comment.created_by.as_uuid())),
        created_at: Set(comment.created_at.as_millis()),
        run_id: Set(comment.run_id.map(|run| id_to_db(run.as_uuid()))),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

/// The comments of `document_id` in number order.
pub async fn list_document_comments(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
) -> Result<Vec<DocumentComment>, StoreError> {
    read_document_comments(db, document_id, false).await
}

/// The comments of `document_id` in number order, read with a locking read, as [`list_documents_locking`] reads.
/// Adding a comment calls it after [`crate::heaps::lock_heap`], so two racing comments can't pick the same number.
pub async fn list_document_comments_locking(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
) -> Result<Vec<DocumentComment>, StoreError> {
    read_document_comments(db, document_id, true).await
}

async fn read_document_comments(
    db: &impl ConnectionTrait,
    document_id: DocumentId,
    lock: bool,
) -> Result<Vec<DocumentComment>, StoreError> {
    let query = document_comments::Entity::find()
        .filter(document_comments::Column::DocumentId.eq(id_to_db(document_id.as_uuid())))
        .order_by_asc(document_comments::Column::Number);
    let rows = crate::items::shared_if(query, lock).all(db).await?;
    rows.into_iter().map(to_document_comment).collect()
}

/// The document and the time of every comment on the documents of `item_id`, which is all that counting them needs.
pub async fn list_document_comment_times_in_item(
    db: &impl ConnectionTrait,
    item_id: ItemId,
) -> Result<Vec<(DocumentId, Timestamp)>, StoreError> {
    let rows = document_comments::Entity::find()
        .select_only()
        .column(document_comments::Column::DocumentId)
        .column(document_comments::Column::CreatedAt)
        .join(
            JoinType::InnerJoin,
            document_comments::Entity::belongs_to(item_documents::Entity)
                .from(document_comments::Column::DocumentId)
                .to(item_documents::Column::Id)
                .into(),
        )
        .filter(item_documents::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .into_tuple::<(String, i64)>()
        .all(db)
        .await?;
    rows.into_iter()
        .map(|(document_id, created_at)| {
            let read = RowReader {
                table: COMMENTS,
                id: &document_id,
            };
            Ok((
                DocumentId::from_uuid(read.uuid(&document_id)?),
                read.timestamp(created_at)?,
            ))
        })
        .collect()
}

fn to_document_comment(row: document_comments::Model) -> Result<DocumentComment, StoreError> {
    let read = RowReader {
        table: COMMENTS,
        id: &row.id,
    };
    let positive = |raw: i32| {
        u32::try_from(raw)
            .ok()
            .and_then(DocumentCommentNumber::new)
            .ok_or_else(|| read.corrupt(format!("number {raw} is not positive")))
    };
    Ok(DocumentComment {
        id: DocumentCommentId::from_uuid(read.uuid(&row.id)?),
        document_id: DocumentId::from_uuid(read.uuid(&row.document_id)?),
        number: positive(row.number)?,
        version_id: DocumentVersionId::from_uuid(read.uuid(&row.version_id)?),
        block: row.block_key.map(BlockKey::new),
        reply_to: row.reply_to.map(positive).transpose()?,
        body: CommentBody::from_stored(row.body),
        created_by: UserId::from_uuid(read.uuid(&row.created_by)?),
        created_at: read.timestamp(row.created_at)?,
        run_id: row
            .run_id
            .as_deref()
            .map(|raw| read.uuid(raw).map(RunId::from_uuid))
            .transpose()?,
    })
}

/// Stores an image of an item under its address. When the item has it already (the same bytes are the same address),
/// the row that is there keeps its id, type and bytes, and only its `created_at` moves to this upload's: an image just
/// uploaded again is new to the unused-image remover, whose grace starts over, so the publish that follows doesn't
/// find it removed. Needs no lock, so concurrent uploads of the same bytes are both fine.
pub async fn insert_image(
    db: &impl ConnectionTrait,
    id: uuid::Uuid,
    item_id: ItemId,
    address: &ImageAddress,
    image_type: ImageType,
    bytes: Vec<u8>,
    created_at: Timestamp,
) -> Result<(), StoreError> {
    document_images::Entity::insert(document_images::ActiveModel {
        id: Set(id_to_db(&id)),
        item_id: Set(id_to_db(item_id.as_uuid())),
        sha256: Set(address.sha().to_owned()),
        content_type: Set(image_type.content_type().to_owned()),
        bytes: Set(bytes),
        created_at: Set(created_at.as_millis()),
    })
    .on_conflict(
        OnConflict::columns([document_images::Column::ItemId, document_images::Column::Sha256])
            .update_column(document_images::Column::CreatedAt)
            .to_owned(),
    )
    .exec_without_returning(db)
    .await?;
    Ok(())
}

/// How many images the item stores and their bytes together, every one counted whether a version names it or not.
/// Reads each image's length, not its bytes; the count of images per item is capped, so the rows are few. A locking
/// read (`FOR SHARE`, which Postgres refuses with an aggregate, hence one row per image), so that under the heap's
/// lock it sees what committed while the caller waited, not an older snapshot.
pub async fn measure_item_images(db: &impl ConnectionTrait, item_id: ItemId) -> Result<(u64, u64), StoreError> {
    let lengths = document_images::Entity::find()
        .lock_shared()
        .select_only()
        .expr(image_length(db))
        .filter(document_images::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .into_tuple::<i64>()
        .all(db)
        .await?;
    let bytes = lengths.iter().map(|length| u64::try_from(*length).unwrap_or(0)).sum();
    Ok((lengths.len() as u64, bytes))
}

/// The byte length of an image's `bytes` column. Its SQL type differs by database (Postgres gives int4), and decoding
/// is strict, so it is cast.
fn image_length(db: &impl ConnectionTrait) -> sea_orm::sea_query::SimpleExpr {
    Expr::cust(match db.get_database_backend() {
        DatabaseBackend::MySql => "CAST(LENGTH(bytes) AS SIGNED)",
        _ => "CAST(LENGTH(bytes) AS BIGINT)",
    })
}

/// An image no version of its item names, as the operator's command lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusedImage {
    pub id: uuid::Uuid,
    pub sha256: String,
    pub bytes: u64,
}

/// The IDs of the items that have an image created before `cutoff`, in ID order.
pub async fn list_items_with_images_before(
    db: &impl ConnectionTrait,
    cutoff: Timestamp,
) -> Result<Vec<ItemId>, StoreError> {
    let rows = document_images::Entity::find()
        .select_only()
        .column(document_images::Column::ItemId)
        .distinct()
        .filter(document_images::Column::CreatedAt.lt(cutoff.as_millis()))
        .order_by_asc(document_images::Column::ItemId)
        .into_tuple::<String>()
        .all(db)
        .await?;
    rows.into_iter()
        .map(|raw| {
            let read = RowReader {
                table: IMAGES,
                id: &raw,
            };
            Ok(ItemId::from_uuid(read.uuid(&raw)?))
        })
        .collect()
}

/// The images of `item_id` created before `cutoff` that no version of any document of the item names, that is, whose
/// `image:<sha256>` is in the source of none, in ID order. Reads their lengths, not their bytes, and no source: the
/// database looks for each image's address in the item's sources, one query per image (an item's images are capped).
/// Locking reads, as [`measure_item_images`] reads, so that under the heap's lock they see what committed while the
/// caller waited.
pub async fn list_unused_images_locking(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    cutoff: Timestamp,
) -> Result<Vec<UnusedImage>, StoreError> {
    let old = document_images::Entity::find()
        .lock_shared()
        .select_only()
        .column(document_images::Column::Id)
        .column(document_images::Column::Sha256)
        .expr(image_length(db))
        .filter(document_images::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(document_images::Column::CreatedAt.lt(cutoff.as_millis()))
        .order_by_asc(document_images::Column::Id)
        .into_tuple::<(String, String, i64)>()
        .all(db)
        .await?;
    let mut unused = Vec::new();
    for (id, sha256, length) in old {
        if is_image_named(db, item_id, &sha256).await? {
            continue;
        }
        let read = RowReader { table: IMAGES, id: &id };
        unused.push(UnusedImage {
            id: read.uuid(&id)?,
            sha256,
            bytes: u64::try_from(length).unwrap_or(0),
        });
    }
    Ok(unused)
}

/// Whether the source of some version of a document of `item_id` holds `image:<sha>`, with a locking read. The hash is
/// hex, so it has no `LIKE` wildcards; MySQL and SQLite match `LIKE` without regard to case, which only keeps more.
async fn is_image_named(db: &impl ConnectionTrait, item_id: ItemId, sha: &str) -> Result<bool, StoreError> {
    let query = document_versions::Entity::find()
        .select_only()
        .column(document_versions::Column::Id)
        .join(
            JoinType::InnerJoin,
            document_versions::Entity::belongs_to(item_documents::Entity)
                .from(document_versions::Column::DocumentId)
                .to(item_documents::Column::Id)
                .into(),
        )
        .filter(item_documents::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(document_versions::Column::Source.like(format!("%image:{sha}%")))
        .limit(1);
    let found = crate::items::shared_if(query, true)
        .into_tuple::<String>()
        .one(db)
        .await?;
    Ok(found.is_some())
}

/// Deletes the images with `ids`. Nothing references an image.
pub async fn delete_images(db: &impl ConnectionTrait, ids: &[uuid::Uuid]) -> Result<(), StoreError> {
    document_images::Entity::delete_many()
        .filter(document_images::Column::Id.is_in(ids.iter().map(id_to_db)))
        .exec(db)
        .await?;
    Ok(())
}

/// Whether the item has the image with hash `sha`. Reads no bytes. A locking read, as
/// [`measure_item_images`] is.
pub async fn has_image(db: &impl ConnectionTrait, item_id: ItemId, sha: &str) -> Result<bool, StoreError> {
    let found = document_images::Entity::find()
        .lock_shared()
        .select_only()
        .column(document_images::Column::Id)
        .filter(document_images::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(document_images::Column::Sha256.eq(sha))
        .into_tuple::<String>()
        .one(db)
        .await?;
    Ok(found.is_some())
}

/// The type and bytes of the image of `item_id` with hash `sha`, if it has one.
pub async fn find_image(
    db: &impl ConnectionTrait,
    item_id: ItemId,
    sha: &str,
) -> Result<Option<(ImageType, Vec<u8>)>, StoreError> {
    let row = document_images::Entity::find()
        .filter(document_images::Column::ItemId.eq(id_to_db(item_id.as_uuid())))
        .filter(document_images::Column::Sha256.eq(sha))
        .one(db)
        .await?;
    row.map(|row| {
        let image_type = ImageType::from_code(&row.content_type).ok_or_else(|| {
            StoreError::corrupt(IMAGES, &row.id, format!("unknown content type {:?}", row.content_type))
        })?;
        Ok((image_type, row.bytes))
    })
    .transpose()
}
