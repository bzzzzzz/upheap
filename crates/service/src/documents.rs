//! Document use cases: publishing a document or a version of one, and reading them.
//!
//! Everything about a document is append-only, so a publish only inserts, never conflicts with another and needs no
//! `If-Match` (architecture.md, Data model). Reading a version gives its source and the blocks it was split into when
//! it was published.

use std::collections::{BTreeSet, HashMap};

use domain::audit::AuditAction;
use domain::document::{
    Block, BlockKey, Document, DocumentNumber, DocumentVersion, MAX_DOCUMENTS, MAX_VERSIONS, NewDocumentVersion,
    VersionNumber,
};
use domain::document_diff::{BlockSide, DiffBlock, diff_blocks};
use domain::document_image::{ImageAddress, ImageType, image_destinations};
use domain::handle::{Handle, ItemKey};
use domain::heap::Heap;
use domain::item::Item;
use domain::permission::Permission;
use domain::question::last_reviewed_version;
use domain::user::User;
use domain::{DocumentId, DocumentVersionId, Duration, ItemId, Timestamp, UserId, ValidationError};
use store::documents::UnusedImage;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::{authorize_heap, authorize_heap_write, ensure_not_held, find_item_locking_in};
use crate::audit::describe_new_document_version;
use crate::diff_budget::DiffBudget;
use crate::items::in_run;
use crate::{Principal, ServiceError, Services};

/// A document with a summary of each of its versions, oldest first. Who made the document and when is its first
/// version's.
#[derive(Debug)]
pub struct DocumentView {
    pub document: Document,
    /// Every comment on it, replies included.
    pub comments: u32,
    /// The comments added at or after its latest version was published.
    pub new_comments: u32,
    pub versions: Vec<VersionSummaryView>,
}

/// A version without its source, with the user who published it.
#[derive(Debug)]
pub struct VersionSummaryView {
    pub version: DocumentVersion,
    /// Who published it. `None` only if the user can't be found, which users never being deleted rules out.
    pub created_by: Option<User>,
}

/// The images of one item that no version names, with where the item is.
#[derive(Debug)]
pub struct ItemUnusedImages {
    pub team_slug: Handle,
    pub heap_slug: Handle,
    pub item_key: ItemKey,
    pub images: Vec<UnusedImage>,
}

/// A version in full.
#[derive(Debug)]
pub struct DocumentVersionView {
    pub document: DocumentView,
    pub version: VersionSummaryView,
    /// The Markdown, exactly as it was published.
    pub source: String,
    pub blocks: Vec<BlockView>,
    /// The newest version of the document the reader gave a verdict on, from the item's answered document reviews.
    /// `None` when they gave none, and in a diff, which reads no reader's.
    pub last_reviewed: Option<VersionNumber>,
}

/// What changed between two versions of a document.
#[derive(Debug)]
pub struct DocumentDiffView {
    pub from: VersionSummaryView,
    pub to: VersionSummaryView,
    pub blocks: Vec<DiffBlock>,
}

/// A block with its slice of the source.
#[derive(Debug)]
pub struct BlockView {
    pub block: Block,
    pub text: String,
}

impl Services {
    /// Publishes the next document of an item as its version 1, on an open or a closed item.
    /// [`ValidationError::MissingImages`] if its source names an `image:` address the item has no image for.
    pub async fn publish_document(
        &self,
        principal: Principal,
        item_id: ItemId,
        new: NewDocumentVersion,
    ) -> Result<DocumentVersionView, ServiceError> {
        self.publish(principal, item_id, None, new).await
    }

    /// Publishes the next version of document `number` of an item. [`ServiceError::NotFound`] if the item has no
    /// such document, and [`ValidationError::MissingImages`] as [`Services::publish_document`] fails with it.
    pub async fn publish_document_version(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        new: NewDocumentVersion,
    ) -> Result<DocumentVersionView, ServiceError> {
        self.publish(principal, item_id, Some(number), new).await
    }

    async fn publish(
        &self,
        principal: Principal,
        item_id: ItemId,
        existing: Option<DocumentNumber>,
        new: NewDocumentVersion,
    ) -> Result<DocumentVersionView, ServiceError> {
        let max_images = self.document_limits().max_images as usize;
        let images: BTreeSet<String> = image_destinations(&new.source)
            .into_iter()
            .map(|image| image.destination)
            .filter(|destination| destination.starts_with("image:"))
            .collect();
        if images.len() > max_images {
            return Err(ValidationError::TooManyImages { max: max_images }.into());
        }
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let access = authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems)
            .await
            .map_err(|error| in_run(principal, error))?;
        self.check_run_write(&txn, principal, item_id, self.now()).await?;
        ensure_not_held(&txn, principal, &found).await?;
        // Read again under the heap lock, with locking reads: on MySQL a plain read would see the snapshot fixed by
        // the first read above, not what committed while this waited for the lock.
        let item = find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
        // Under the heap's lock, which removing unused images takes too, so an image found here is still there when
        // the version that names it commits, and from then on the version keeps it.
        let mut missing = Vec::new();
        for destination in &images {
            let found = match ImageAddress::parse(destination) {
                Some(address) => store::documents::has_image(&txn, item_id, address.sha()).await?,
                None => false,
            };
            if !found {
                missing.push(destination.clone());
            }
        }
        if !missing.is_empty() {
            return Err(ValidationError::MissingImages { missing }.into());
        }
        let (document, version) = self
            .write_document_version(&txn, &access.heap, principal, &item, existing, &new)
            .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            heap_id = %access.heap.id,
            item_id = %item_id,
            document = document.number.get(),
            version = version.number.get(),
            user_id = %principal.user_id,
            blocks = new.blocks.len(),
            "document published"
        );
        // Read after the commit, so the answer lists every version there is, not those the transaction's snapshot
        // had when it began.
        build_version_view(&self.db, document, Some(version.number), Some(principal.user_id)).await
    }

    /// Numbers and inserts a version of a document of `item`, and the document itself when `existing` is `None`, with
    /// the entry for it. The caller holds the lock of `heap`, the item's.
    async fn write_document_version(
        &self,
        txn: &impl ConnectionTrait,
        heap: &Heap,
        principal: Principal,
        item: &Item,
        existing: Option<DocumentNumber>,
        new: &NewDocumentVersion,
    ) -> Result<(Document, DocumentVersion), ServiceError> {
        let now = self.now();
        let (document, number) = match existing {
            Some(number) => {
                let document = store::documents::find_document(txn, item.id, number)
                    .await?
                    .ok_or(ServiceError::NotFound)?;
                let versions = store::documents::list_version_numbers_locking(txn, document.id).await?;
                if versions.len() >= MAX_VERSIONS {
                    return Err(ServiceError::TooManyVersions);
                }
                (document, VersionNumber::after(versions))
            }
            None => {
                let documents = store::documents::list_documents_locking(txn, item.id).await?;
                if documents.len() >= MAX_DOCUMENTS {
                    return Err(ServiceError::TooManyDocuments);
                }
                let document = Document {
                    id: DocumentId::from_uuid(self.new_id(now)),
                    item_id: item.id,
                    number: DocumentNumber::after(documents.iter().map(|document| document.number)),
                };
                store::documents::insert_document(txn, &document).await?;
                (document, VersionNumber::FIRST)
            }
        };
        let version = DocumentVersion {
            id: DocumentVersionId::from_uuid(self.new_id(now)),
            document_id: document.id,
            number,
            title: new.title.clone(),
            created_by: principal.user_id,
            created_at: now,
            run_id: principal.run,
        };
        store::documents::insert_version(txn, &version, &new.source, &new.blocks).await?;
        let entry = self.item_audit_entry(
            heap,
            principal,
            AuditAction::DocumentPublished,
            item,
            describe_new_document_version(&document, &version),
            now,
        );
        store::audit::insert_audit_entry(txn, &entry).await?;
        Ok((document, version))
    }

    /// The documents of an item in number order, each with a summary of every version.
    ///
    /// Size assumption: an item has at most [`MAX_DOCUMENTS`] documents and a document [`MAX_VERSIONS`] versions, so
    /// this returns every document with every version summary, without paging.
    pub async fn list_documents(
        &self,
        principal: Principal,
        item_id: ItemId,
    ) -> Result<Vec<DocumentView>, ServiceError> {
        self.authorize_item_read(principal, item_id).await?;
        build_document_views(&self.db, item_id).await
    }

    /// Version `version` of document `number` of an item, or its latest when `version` is `None`.
    /// [`ServiceError::NotFound`] if there is no such document or version.
    pub async fn read_document_version(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        version: Option<VersionNumber>,
    ) -> Result<DocumentVersionView, ServiceError> {
        self.authorize_item_read(principal, item_id).await?;
        let document = store::documents::find_document(&self.db, item_id, number)
            .await?
            .ok_or(ServiceError::NotFound)?;
        build_version_view(&self.db, document, version, Some(principal.user_id)).await
    }

    /// What changed from version `from` to version `to` of document `number` of an item, block by block. `to` is the
    /// latest version when `None`, and `from` the one before `to`. [`ServiceError::NotFound`] if there is no such
    /// document or version, and [`ValidationError::FromNotOlder`] unless `from` is older than `to`.
    pub async fn diff_document_versions(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        from: Option<VersionNumber>,
        to: Option<VersionNumber>,
    ) -> Result<DocumentDiffView, ServiceError> {
        self.authorize_item_read(principal, item_id).await?;
        let document = store::documents::find_document(&self.db, item_id, number)
            .await?
            .ok_or(ServiceError::NotFound)?;
        // Two plain reads, not a transaction: versions are append-only and never change, so a version read twice is
        // the same.
        let to = build_version_view(&self.db, document.clone(), to, None).await?;
        let from = match from {
            Some(from) => Some(from),
            None => VersionNumber::new(to.version.version.number.get() - 1),
        };
        let from = from
            .filter(|from| *from < to.version.version.number)
            .ok_or(ValidationError::FromNotOlder)?;
        let from = build_version_view(&self.db, document, Some(from), None).await?;
        let (old, new) = (block_sides(&from.blocks), block_sides(&to.blocks));
        let blocks = self
            .run_blocking(&self.diff_permits, move || Ok(diff_within_budget(&old, &new)))
            .await?;
        Ok(DocumentDiffView {
            from: from.version,
            to: to.version,
            blocks,
        })
    }

    /// Stores `bytes` as an image of the item and gives its address, which is the same when the item has the image
    /// already. The caller checks the size. [`ValidationError::UnsupportedImage`] unless the bytes are a PNG, JPEG,
    /// GIF or WebP image. Needs the permission publishing a document needs. For an image the item doesn't have yet,
    /// fails with [`ServiceError::TooManyItemImages`] when the item stores the most images it may, and with
    /// [`ServiceError::ItemImagesTooLarge`] when this one would take its images past the most bytes they may take
    /// together ([`DocumentLimits`](crate::DocumentLimits)); both are read under the heap's lock.
    pub async fn upload_document_image(
        &self,
        principal: Principal,
        item_id: ItemId,
        bytes: Vec<u8>,
    ) -> Result<(ImageAddress, ImageType), ServiceError> {
        let image_type = ImageType::sniff(&bytes).ok_or(ValidationError::UnsupportedImage)?;
        let address = ImageAddress::from_bytes(&bytes);
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let access = authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems)
            .await
            .map_err(|error| in_run(principal, error))?;
        self.check_run_write(&txn, principal, item_id, self.now()).await?;
        ensure_not_held(&txn, principal, &found).await?;
        // Read again under the heap lock, with locking reads as publishing does: on MySQL a plain read would see the
        // snapshot fixed by the first read above, and two uploads could both pass the caps.
        find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
        if !store::documents::has_image(&txn, item_id, address.sha()).await? {
            let limits = self.document_limits();
            let (count, stored_bytes) = store::documents::measure_item_images(&txn, item_id).await?;
            if count >= u64::from(limits.item_max_images) {
                return Err(ServiceError::TooManyItemImages {
                    max: limits.item_max_images,
                });
            }
            if stored_bytes.saturating_add(bytes.len() as u64) > limits.item_images_max_bytes {
                return Err(ServiceError::ItemImagesTooLarge {
                    max_bytes: limits.item_images_max_bytes,
                });
            }
        }
        let now = self.now();
        store::documents::insert_image(&txn, self.new_id(now), item_id, &address, image_type, bytes, now).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(item_id = %item_id, user_id = %principal.user_id, image = address.sha(), "document image uploaded");
        Ok((address, image_type))
    }

    /// The type and bytes of the image of the item with hash `sha`. [`ServiceError::NotFound`] if the item has no
    /// such image, or `sha` isn't a hash.
    pub async fn read_document_image(
        &self,
        principal: Principal,
        item_id: ItemId,
        sha: &str,
    ) -> Result<(ImageType, Vec<u8>), ServiceError> {
        self.authorize_item_read(principal, item_id).await?;
        let address = ImageAddress::from_sha(sha).ok_or(ServiceError::NotFound)?;
        store::documents::find_image(&self.db, item_id, address.sha())
            .await?
            .ok_or(ServiceError::NotFound)
    }

    /// The images of items that no version of any document of their item names and that were uploaded more than
    /// `older_than` ago, item by item, each handed to `found` once its transaction is over, so that on an error the
    /// items already handed over are what was removed. With `apply` it deletes them; without, it only reads them. Each item runs in
    /// one transaction under its heap's lock, as publishing and uploading do, so a version published meanwhile either
    /// committed before (its images are used) or waits until after. An item that moved to another heap since it was
    /// first read is skipped. For the operator's command: no principal and no audit entry.
    pub async fn remove_unused_document_images(
        &self,
        older_than: Duration,
        apply: bool,
        mut found: impl FnMut(ItemUnusedImages),
    ) -> Result<(), ServiceError> {
        // A cutoff before the first representable instant has no image older than it.
        let Some(cutoff) = self.now().checked_sub(older_than) else {
            return Ok(());
        };
        for item_id in store::documents::list_items_with_images_before(&self.db, cutoff).await? {
            let Some(item) = store::items::find_item(&self.db, item_id).await? else {
                continue;
            };
            // The heap's lock first, before any other read: on MySQL a transaction's first plain read fixes its snapshot.
            let txn = self.db.begin().await.map_err(StoreError::from)?;
            let Some(heap) = store::heaps::lock_heap(&txn, item.heap_id).await? else {
                continue;
            };
            let Some(locked) = store::items::find_item_locking(&txn, item_id).await? else {
                continue;
            };
            if locked.heap_id != heap.id {
                continue;
            }
            let images = store::documents::list_unused_images_locking(&txn, item_id, cutoff).await?;
            if images.is_empty() {
                continue;
            }
            let team = store::teams::find_team(&txn, heap.team_id)
                .await?
                .ok_or(ServiceError::NotFound)?;
            if apply {
                let ids: Vec<_> = images.iter().map(|image| image.id).collect();
                store::documents::delete_images(&txn, &ids).await?;
                txn.commit().await.map_err(StoreError::from)?;
            }
            found(ItemUnusedImages {
                team_slug: team.slug,
                heap_slug: heap.slug,
                item_key: locked.key,
                images,
            });
        }
        Ok(())
    }

    /// Checks the caller may read the item, as reading the item does.
    pub(crate) async fn authorize_item_read(&self, principal: Principal, item_id: ItemId) -> Result<(), ServiceError> {
        let item = store::items::find_item(&self.db, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        authorize_heap(&self.db, principal, item.heap_id, Permission::ViewHeap).await?;
        Ok(())
    }
}

/// The documents of an item in number order, each with a summary of every version and its publisher. Plain reads:
/// documents are append-only.
pub(crate) async fn build_document_views(
    db: &impl ConnectionTrait,
    item_id: ItemId,
) -> Result<Vec<DocumentView>, ServiceError> {
    let documents = store::documents::list_documents(db, item_id).await?;
    let versions = store::documents::list_versions_in_item(db, item_id).await?;
    let users = load_users(db, &version_authors(&versions)).await?;
    let comment_times = store::documents::list_document_comment_times_in_item(db, item_id).await?;
    let mut by_document: HashMap<DocumentId, Vec<DocumentVersion>> = HashMap::new();
    for version in versions {
        by_document.entry(version.document_id).or_default().push(version);
    }
    Ok(documents
        .into_iter()
        .map(|document| {
            let versions = summaries(by_document.remove(&document.id).unwrap_or_default(), &users);
            let (comments, new_comments) = count_comments(&comment_times, &document, &versions);
            DocumentView {
                versions,
                comments,
                new_comments,
                document,
            }
        })
        .collect())
}

/// Version `number` of `document`, or its latest, in full, with the newest version `reader` gave a verdict on when a
/// reader is given (the diff needs none).
async fn build_version_view(
    db: &impl ConnectionTrait,
    document: Document,
    number: Option<VersionNumber>,
    reader: Option<UserId>,
) -> Result<DocumentVersionView, ServiceError> {
    let versions = store::documents::list_versions(db, document.id).await?;
    let last_reviewed = match reader {
        Some(reader) => {
            let questions = store::questions::list_questions(db, document.item_id).await?;
            last_reviewed_version(&questions, document.number, reader)
        }
        None => None,
    };
    let users = load_users(db, &version_authors(&versions)).await?;
    let summaries = summaries(versions, &users);
    let comment_times = store::documents::list_document_comment_times_in_item(db, document.item_id).await?;
    let (comments, new_comments) = count_comments(&comment_times, &document, &summaries);
    let chosen = match number {
        Some(number) => summaries.iter().position(|summary| summary.version.number == number),
        None => summaries.len().checked_sub(1),
    }
    .ok_or(ServiceError::NotFound)?;
    let version_id = summaries[chosen].version.id;
    let source = store::documents::find_source(db, version_id)
        .await?
        .ok_or_else(|| StoreError::corrupt("document_versions", &version_id.to_string(), "source is missing"))?;
    let blocks = store::documents::list_blocks(db, version_id)
        .await?
        .into_iter()
        .map(|block| {
            let text = block.text(&source).map(str::to_owned).ok_or_else(|| {
                StoreError::corrupt(
                    "document_blocks",
                    &version_id.to_string(),
                    "a block is outside the source",
                )
            })?;
            Ok(BlockView { block, text })
        })
        .collect::<Result<Vec<_>, StoreError>>()?;
    let version = VersionSummaryView {
        version: summaries[chosen].version.clone(),
        created_by: summaries[chosen].created_by.clone(),
    };
    Ok(DocumentVersionView {
        document: DocumentView {
            comments,
            new_comments,
            document,
            versions: summaries,
        },
        version,
        source,
        blocks,
        last_reviewed,
    })
}

/// The diff from `old` to `new` within a read's budget: a version may hold dozens of long blocks with their words
/// reordered, each of which takes about a second to diff in full, or so many short blocks that matching them does.
fn diff_within_budget(old: &[BlockSide], new: &[BlockSide]) -> Vec<DiffBlock> {
    let budget = DiffBudget::start();
    diff_blocks(old, new, Some(budget.ends()), |old, new| budget.diff(old, new))
}

fn block_sides(blocks: &[BlockView]) -> Vec<BlockSide> {
    blocks
        .iter()
        .map(|block| BlockSide {
            key: block.block.key.clone(),
            kind: block.block.kind,
            text: block.text.clone(),
        })
        .collect()
}

fn version_authors(versions: &[DocumentVersion]) -> Vec<UserId> {
    versions
        .iter()
        .map(|version| version.created_by)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(crate) async fn load_users(db: &impl ConnectionTrait, ids: &[UserId]) -> Result<HashMap<UserId, User>, StoreError> {
    Ok(store::users::list_users(db, ids)
        .await?
        .into_iter()
        .map(|user| (user.id, user))
        .collect())
}

/// A document's comments, all and those added at or after its latest version was published, counted from the time of
/// every comment of the item.
fn count_comments(
    times: &[(DocumentId, Timestamp)],
    document: &Document,
    versions: &[VersionSummaryView],
) -> (u32, u32) {
    let latest = versions.last().map(|summary| summary.version.created_at);
    let mine = times.iter().filter(|(id, _)| *id == document.id);
    let all = mine.clone().count();
    let new = mine
        .filter(|(_, at)| latest.is_some_and(|latest| *at >= latest))
        .count();
    (
        u32::try_from(all).unwrap_or(u32::MAX),
        u32::try_from(new).unwrap_or(u32::MAX),
    )
}

/// The text of each block of a version, by key, read from its source and its stored blocks.
pub(crate) async fn read_block_texts(
    db: &impl ConnectionTrait,
    version_id: DocumentVersionId,
) -> Result<HashMap<BlockKey, String>, StoreError> {
    let source = store::documents::find_source(db, version_id)
        .await?
        .ok_or_else(|| StoreError::corrupt("document_versions", &version_id.to_string(), "source is missing"))?;
    store::documents::list_blocks(db, version_id)
        .await?
        .into_iter()
        .map(|block| {
            let text = block.text(&source).map(str::to_owned).ok_or_else(|| {
                StoreError::corrupt(
                    "document_blocks",
                    &version_id.to_string(),
                    "a block is outside the source",
                )
            })?;
            Ok((block.key, text))
        })
        .collect()
}

fn summaries(versions: Vec<DocumentVersion>, users: &HashMap<UserId, User>) -> Vec<VersionSummaryView> {
    versions
        .into_iter()
        .map(|version| VersionSummaryView {
            created_by: users.get(&version.created_by).cloned(),
            version,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use domain::document::BlockKind;
    use domain::document_diff::BlockChange;
    use googletest::prelude::*;

    use super::*;
    use crate::diff_budget::READ_DIFF_BUDGET;
    use crate::diff_budget::costly::{random_words, reordered_pair};

    fn paragraph(key: String, text: String) -> BlockSide {
        BlockSide {
            key: BlockKey::new(key),
            kind: BlockKind::Paragraph,
            text,
        }
    }

    #[gtest]
    fn a_diff_of_many_costly_blocks_gives_up_its_word_diffs_within_the_budget() {
        // 200 blocks of 10,000 one-letter words, each with its words reversed in the new version: every word is shared,
        // so the count lets each through, and each full word diff takes about a second. A deadline per block alone
        // would take 200 times 20 ms, well past the bound.
        let (before, after) = reordered_pair(&random_words(10_000), 10_000);
        let old: Vec<_> = (0..200).map(|n| paragraph(format!("old{n}"), before.clone())).collect();
        let new: Vec<_> = (0..200).map(|n| paragraph(format!("new{n}"), after.clone())).collect();
        let started = Instant::now();

        let blocks = diff_within_budget(&old, &new);

        // The budget, and time to diff the keys and copy the blocks around it.
        expect_that!(started.elapsed(), lt(READ_DIFF_BUDGET + Duration::from_secs(2)));
        expect_that!(
            blocks,
            each(all!(
                field!(DiffBlock.change, eq(&BlockChange::Changed)),
                field!(DiffBlock.words, none())
            ))
        );
        expect_that!(blocks.len(), eq(200));
    }

    #[gtest]
    fn a_diff_of_many_blocks_with_none_in_common_matches_them_within_the_budget() {
        // 40,000 one-word blocks, about 120 KB, and as many others: matching their keys in full takes about 18 s.
        let old: Vec<_> = (0..40_000)
            .map(|n| paragraph(format!("old{n}"), "a".to_owned()))
            .collect();
        let new: Vec<_> = (0..40_000)
            .map(|n| paragraph(format!("new{n}"), "b".to_owned()))
            .collect();
        let started = Instant::now();

        let blocks = diff_within_budget(&old, &new);

        expect_that!(started.elapsed(), lt(READ_DIFF_BUDGET + Duration::from_secs(2)));
        expect_that!(blocks.len(), eq(40_000));
        expect_that!(blocks, each(field!(DiffBlock.change, eq(&BlockChange::Changed))));
    }
}
