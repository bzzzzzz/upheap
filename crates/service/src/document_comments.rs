//! Comments on documents: adding one on a block or on the whole document, replying in a thread, and reading them.
//!
//! Like an item's comments, a comment is its own append-only row: adding one changes neither the item's version nor
//! the document, and it needs no `If-Match`. Every add answers with the new comment's number and the document's whole list, so a client re-renders
//! from one response.

use std::collections::{BTreeSet, HashMap};

use domain::audit::AuditAction;
use domain::comment::CommentBody;
use domain::document::{
    BlockKey, Document, DocumentComment, DocumentCommentNumber, DocumentNumber, DocumentVersion, VersionNumber,
};
use domain::heap::Heap;
use domain::item::Item;
use domain::permission::Permission;
use domain::user::User;
use domain::validation::ValidationError;
use domain::{DocumentCommentId, DocumentVersionId, ItemId, UserId};
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::{authorize_heap_write, ensure_not_held, find_item_locking_in};
use crate::audit::describe_new_document_comment;
use crate::documents::{load_users, read_block_texts};
use crate::items::in_run;
use crate::{Principal, ServiceError, Services};

/// A comment on a document with what a client shows beside it.
#[derive(Debug)]
pub struct DocumentCommentView {
    pub comment: DocumentComment,
    /// The number of the version it was made on.
    pub version: VersionNumber,
    /// Who wrote it. `None` only if the user can't be found, which users never being deleted rules out.
    pub created_by: Option<User>,
    /// On a root on a block: the block's text in the version the comment was made on, to quote where the block isn't
    /// shown. `None` otherwise.
    pub block_text: Option<String>,
}

/// What adding a comment answers: the new comment's number and every comment of the document.
#[derive(Debug)]
pub struct AddedDocumentComment {
    pub added: DocumentCommentNumber,
    pub comments: Vec<DocumentCommentView>,
}

/// What a comment is added to.
enum Placement {
    /// A new thread on `block` (or on the whole document) of `version`.
    Root {
        version: DocumentVersion,
        block: Option<BlockKey>,
    },
    /// A reply in the thread of the root numbered `to`, on the document's latest version.
    Reply {
        version: DocumentVersion,
        to: DocumentCommentNumber,
    },
}

impl Services {
    /// Every comment of document `number` of an item in number order, or with `since` only the threads (a root and all
    /// its replies) with a comment created at or after the time version `since` was published. [`ServiceError::NotFound`]
    /// if the item has no such document, or the document no such version.
    ///
    /// Size assumption: a document has at most a few hundred comments, so this returns all of them without paging.
    /// Revisit if one ever carries thousands.
    pub async fn list_document_comments(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        since: Option<VersionNumber>,
    ) -> Result<Vec<DocumentCommentView>, ServiceError> {
        self.authorize_item_read(principal, item_id).await?;
        let document = store::documents::find_document(&self.db, item_id, number)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let views = build_comment_views(&self.db, &document).await?;
        let Some(since) = since else {
            return Ok(views);
        };
        let from = store::documents::list_versions(&self.db, document.id)
            .await?
            .into_iter()
            .find(|version| version.number == since)
            .ok_or(ServiceError::NotFound)?
            .created_at;
        let threads: BTreeSet<DocumentCommentNumber> = views
            .iter()
            .filter(|view| view.comment.created_at >= from)
            .map(|view| view.comment.reply_to.unwrap_or(view.comment.number))
            .collect();
        Ok(views
            .into_iter()
            .filter(|view| threads.contains(&view.comment.reply_to.unwrap_or(view.comment.number)))
            .collect())
    }

    /// Adds a comment on version `version` of document `number`, or its latest when `version` is `None`, on `block`
    /// of that version or on the whole document when `block` is `None`. The answer names the new comment. Fails with [`ValidationError::UnknownVersion`] or
    /// [`ValidationError::UnknownBlock`] when the document or the version doesn't have what is named.
    pub async fn add_document_comment(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        body: CommentBody,
        version: Option<VersionNumber>,
        block: Option<BlockKey>,
    ) -> Result<AddedDocumentComment, ServiceError> {
        self.add_to_document(principal, item_id, number, body, |versions, _| {
            let version = match version {
                Some(number) => versions
                    .into_iter()
                    .find(|candidate| candidate.number == number)
                    .ok_or(ValidationError::UnknownVersion)?,
                None => latest(versions)?,
            };
            Ok(Placement::Root { version, block })
        })
        .await
    }

    /// Adds a reply to comment `comment` of document `number`, in that comment's thread: the reply is to the thread's
    /// root, so replying to a reply puts the new comment beside it. [`ServiceError::NotFound`] if the document or the
    /// comment doesn't exist. The reply is made on the document's latest version.
    pub async fn add_document_reply(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        comment: DocumentCommentNumber,
        body: CommentBody,
    ) -> Result<AddedDocumentComment, ServiceError> {
        self.add_to_document(principal, item_id, number, body, |versions, existing| {
            let target = existing
                .iter()
                .find(|candidate| candidate.number == comment)
                .ok_or(ServiceError::NotFound)?;
            Ok(Placement::Reply {
                version: latest(versions)?,
                to: target.reply_to.unwrap_or(target.number),
            })
        })
        .await
    }

    /// The write both adds share: authorize as adding an item comment does, find the document, say where the comment
    /// goes with `place` (given the document's versions and its comments, read under the heap lock), write it, and
    /// answer with the list read after the commit.
    async fn add_to_document(
        &self,
        principal: Principal,
        item_id: ItemId,
        number: DocumentNumber,
        body: CommentBody,
        place: impl FnOnce(Vec<DocumentVersion>, &[DocumentComment]) -> Result<Placement, ServiceError>,
    ) -> Result<AddedDocumentComment, ServiceError> {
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
        let document = store::documents::find_document(&txn, item.id, number)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let existing = store::documents::list_document_comments_locking(&txn, document.id).await?;
        let versions = store::documents::list_versions_locking(&txn, document.id).await?;
        let placement = place(versions, &existing)?;
        let comment = self
            .write_document_comment(
                &txn,
                &access.heap,
                principal,
                &item,
                &document,
                &existing,
                placement,
                body,
            )
            .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            heap_id = %access.heap.id,
            item_id = %item_id,
            document = document.number.get(),
            comment = comment.number.get(),
            reply = comment.reply_to.is_some(),
            user_id = %principal.user_id,
            "document comment added"
        );
        // Read after the commit, as publishing does.
        let comments = build_comment_views(&self.db, &document).await?;
        Ok(AddedDocumentComment {
            added: comment.number,
            comments,
        })
    }

    /// Numbers and inserts a comment on `document` by the caller, with its audit entry. The caller holds the lock of
    /// `heap`, the item's, and read `existing` after taking it.
    #[allow(clippy::too_many_arguments)] // Each is a different part of what one insert and its entry need.
    async fn write_document_comment(
        &self,
        txn: &impl ConnectionTrait,
        heap: &Heap,
        principal: Principal,
        item: &Item,
        document: &Document,
        existing: &[DocumentComment],
        placement: Placement,
        body: CommentBody,
    ) -> Result<DocumentComment, ServiceError> {
        let now = self.now();
        let (version, block, reply_to) = match placement {
            Placement::Root { version, block } => {
                if let Some(key) = &block {
                    let blocks = store::documents::list_blocks(txn, version.id).await?;
                    if !blocks.iter().any(|candidate| candidate.key == *key) {
                        return Err(ValidationError::UnknownBlock.into());
                    }
                }
                (version, block, None)
            }
            Placement::Reply { version, to } => (version, None, Some(to)),
        };
        let comment = DocumentComment {
            id: DocumentCommentId::from_uuid(self.new_id(now)),
            document_id: document.id,
            number: DocumentCommentNumber::after(existing.iter().map(|comment| comment.number)),
            version_id: version.id,
            block,
            reply_to,
            body,
            created_by: principal.user_id,
            created_at: now,
            run_id: principal.run,
        };
        store::documents::insert_document_comment(txn, &comment).await?;
        let entry = self.item_audit_entry(
            heap,
            principal,
            AuditAction::DocumentCommentAdded,
            item,
            describe_new_document_comment(document, &comment, version.number),
            now,
        );
        store::audit::insert_audit_entry(txn, &entry).await?;
        Ok(comment)
    }
}

/// The last of a document's versions, which a document always has.
fn latest(versions: Vec<DocumentVersion>) -> Result<DocumentVersion, ServiceError> {
    versions
        .into_iter()
        .max_by_key(|version| version.number)
        .ok_or_else(|| StoreError::corrupt("item_documents", "", "the document has no version").into())
}

/// The comments of `document` in number order, each with its version's number, its author and, on a root on a block,
/// the block's text. Plain reads: comments are append-only.
async fn build_comment_views(
    db: &impl ConnectionTrait,
    document: &Document,
) -> Result<Vec<DocumentCommentView>, ServiceError> {
    let comments = store::documents::list_document_comments(db, document.id).await?;
    let versions = store::documents::list_versions(db, document.id).await?;
    let numbers: HashMap<DocumentVersionId, VersionNumber> =
        versions.iter().map(|version| (version.id, version.number)).collect();
    let authors: Vec<UserId> = comments
        .iter()
        .map(|comment| comment.created_by)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let users = load_users(db, &authors).await?;
    // Once per version the roots on blocks were made on: reading a version's source can be large.
    let wanted: BTreeSet<DocumentVersionId> = comments
        .iter()
        .filter(|comment| comment.block.is_some())
        .map(|comment| comment.version_id)
        .collect();
    let mut texts: HashMap<DocumentVersionId, HashMap<BlockKey, String>> = HashMap::new();
    for version_id in wanted {
        texts.insert(version_id, read_block_texts(db, version_id).await?);
    }
    comments
        .into_iter()
        .map(|comment| {
            let corrupt = |problem: &str| StoreError::corrupt("document_comments", &comment.id.to_string(), problem);
            let version = *numbers
                .get(&comment.version_id)
                .ok_or_else(|| corrupt("its version is missing"))?;
            let block_text = comment
                .block
                .as_ref()
                .map(|key| {
                    texts
                        .get(&comment.version_id)
                        .and_then(|blocks| blocks.get(key))
                        .cloned()
                        .ok_or_else(|| corrupt("its block is missing from its version"))
                })
                .transpose()?;
            Ok(DocumentCommentView {
                version,
                created_by: users.get(&comment.created_by).cloned(),
                block_text,
                comment,
            })
        })
        .collect()
}
