//! Document use cases: publishing a document or a version of one, and reading them.
//!
//! Everything about a document is append-only, so a publish only inserts, never conflicts with another and needs no
//! `If-Match` (architecture.md, Data model). Reading a version gives its source and the blocks it was split into when
//! it was published.

use std::collections::{BTreeSet, HashMap};

use domain::audit::AuditAction;
use domain::document::{Block, Document, DocumentNumber, DocumentVersion, NewDocumentVersion, VersionNumber};
use domain::heap::Heap;
use domain::item::Item;
use domain::permission::Permission;
use domain::user::User;
use domain::{DocumentId, DocumentVersionId, ItemId, UserId};
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::{authorize_heap, authorize_heap_write, find_item_locking_in};
use crate::audit::describe_new_document_version;
use crate::items::in_run;
use crate::{Principal, ServiceError, Services};

/// A document with a summary of each of its versions, oldest first. Who made the document and when is its first
/// version's.
#[derive(Debug)]
pub struct DocumentView {
    pub document: Document,
    pub versions: Vec<VersionSummaryView>,
}

/// A version without its source, with the user who published it.
#[derive(Debug)]
pub struct VersionSummaryView {
    pub version: DocumentVersion,
    /// Who published it. `None` only if the user can't be found, which users never being deleted rules out.
    pub created_by: Option<User>,
}

/// A version in full.
#[derive(Debug)]
pub struct DocumentVersionView {
    pub document: DocumentView,
    pub version: VersionSummaryView,
    /// The Markdown, exactly as it was published.
    pub source: String,
    pub blocks: Vec<BlockView>,
}

/// A block with its slice of the source.
#[derive(Debug)]
pub struct BlockView {
    pub block: Block,
    pub text: String,
}

impl Services {
    /// Publishes the next document of an item as its version 1, on an open or a closed item.
    pub async fn publish_document(
        &self,
        principal: Principal,
        item_id: ItemId,
        new: NewDocumentVersion,
    ) -> Result<DocumentVersionView, ServiceError> {
        self.publish(principal, item_id, None, new).await
    }

    /// Publishes the next version of document `number` of an item. [`ServiceError::NotFound`] if the item has no
    /// such document.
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
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let access = authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems)
            .await
            .map_err(|error| in_run(principal, error))?;
        self.check_run_write(&txn, principal, item_id, self.now()).await?;
        // Read again under the heap lock, with locking reads: on MySQL a plain read would see the snapshot fixed by
        // the first read above, not what committed while this waited for the lock.
        let item = find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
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
        build_version_view(&self.db, document, Some(version.number)).await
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
                (document, VersionNumber::after(versions))
            }
            None => {
                let documents = store::documents::list_documents_locking(txn, item.id).await?;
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
    /// Size assumption: an item has a few documents and a document a few dozen versions, so this returns every
    /// document with every version summary, without paging. Revisit if an item ever carries hundreds.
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
        build_version_view(&self.db, document, version).await
    }

    /// Checks the caller may read the item, as reading the item does.
    async fn authorize_item_read(&self, principal: Principal, item_id: ItemId) -> Result<(), ServiceError> {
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
    let users = load_users(db, &versions).await?;
    let mut by_document: HashMap<DocumentId, Vec<DocumentVersion>> = HashMap::new();
    for version in versions {
        by_document.entry(version.document_id).or_default().push(version);
    }
    Ok(documents
        .into_iter()
        .map(|document| DocumentView {
            versions: summaries(by_document.remove(&document.id).unwrap_or_default(), &users),
            document,
        })
        .collect())
}

/// Version `number` of `document`, or its latest, in full.
async fn build_version_view(
    db: &impl ConnectionTrait,
    document: Document,
    number: Option<VersionNumber>,
) -> Result<DocumentVersionView, ServiceError> {
    let versions = store::documents::list_versions(db, document.id).await?;
    let users = load_users(db, &versions).await?;
    let summaries = summaries(versions, &users);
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
            document,
            versions: summaries,
        },
        version,
        source,
        blocks,
    })
}

async fn load_users(
    db: &impl ConnectionTrait,
    versions: &[DocumentVersion],
) -> Result<HashMap<UserId, User>, StoreError> {
    let ids: Vec<UserId> = versions
        .iter()
        .map(|version| version.created_by)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok(store::users::list_users(db, &ids)
        .await?
        .into_iter()
        .map(|user| (user.id, user))
        .collect())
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
