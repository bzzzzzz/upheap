//! Comment use cases: adding a comment to an item.
//!
//! A comment write never changes the item's version, and an item write never changes a comment, so adding one
//! doesn't conflict with someone editing the item (architecture.md, Data model). It answers with the whole item, so
//! a client re-renders from one response.
//!
//! Also the copy of a Jira comment onto an item, which the Jira poll makes as the sync's owner.

use domain::audit::{AuditAction, AuditSource};
use domain::comment::{Comment, CommentBody, CommentError, number_comment};
use domain::heap::Heap;
use domain::item::Item;
use domain::permission::Permission;
use domain::{CommentId, ItemId, Timestamp, UserId};
use store::jira_comments::CommentDirection;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::{authorize_heap_write, ensure_not_held, find_item_locking_in};
use crate::audit::describe_new_comment;
use crate::items::{ItemChildren, ItemView, build_item_view, in_run};
use crate::{Principal, ServiceError, Services};

/// What became of a Jira comment the poll tried to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyOutcome {
    Copied,
    /// Another person's agent holds the item: nothing was written, and the comment waits for a later poll.
    Held,
    /// The item has [`domain::comment::MAX_COMMENTS`] already: nothing was written, and it won't be tried again.
    Full,
    /// The comment can never be copied (its heap is archived, or the text isn't acceptable): nothing was written, and
    /// it won't be tried again. Says why.
    Rejected(String),
}

impl Services {
    /// Adds a comment to an item, open or closed. The new comment is the one with the highest number in the
    /// returned item. The item's version and `updated_at` don't change.
    ///
    /// Fails with [`CommentError::TooMany`](domain::comment::CommentError::TooMany) when the item has
    /// [`MAX_COMMENTS`](domain::comment::MAX_COMMENTS) already.
    pub async fn add_comment(
        &self,
        principal: Principal,
        item_id: ItemId,
        body: CommentBody,
    ) -> Result<ItemView, ServiceError> {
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
        let now = self.now();
        let comment = self
            .write_comment(&txn, &access.heap, principal, &item, body, now)
            .await?;
        let children = ItemChildren::read_locking(&txn, item.id).await?;
        let view = build_item_view(&txn, &access.heap, &access.membership, item, children, now).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(
            heap_id = %access.heap.id,
            item_id = %item_id,
            comment = comment.number.get(),
            user_id = %principal.user_id,
            "comment added"
        );
        Ok(view)
    }

    /// Numbers and inserts a comment on `item` by the caller, with its audit entry. The caller holds the lock of
    /// `heap`, the item's.
    pub(crate) async fn write_comment(
        &self,
        txn: &impl ConnectionTrait,
        heap: &Heap,
        principal: Principal,
        item: &Item,
        body: CommentBody,
        now: Timestamp,
    ) -> Result<Comment, ServiceError> {
        let comments = store::comments::list_comments_locking(txn, item.id).await?;
        let number = number_comment(&comments)?;
        let comment = Comment::new(
            CommentId::from_uuid(self.new_id(now)),
            item.id,
            number,
            body,
            principal.user_id,
            now,
        )
        .written_in(principal.run);
        store::comments::insert_comment(txn, &comment).await?;
        let entry = self.item_audit_entry(
            heap,
            principal,
            AuditAction::CommentAdded,
            item,
            describe_new_comment(&comment),
            now,
        );
        store::audit::insert_audit_entry(txn, &entry).await?;
        Ok(comment)
    }

    /// Copies the Jira comment `jira_comment` of the issue `issue_key` onto `item_id` as a comment by `owner`, the
    /// sync's owner, marked as from Jira, and links the two in the same transaction. The text reads
    /// "**From Jira, <author>** (<issue key>):", then the comment's text as Markdown, cut to
    /// [`CommentBody::MAX_CHARS`] characters (ending in `…`) when longer.
    ///
    /// Checked as [`Self::add_comment`] checks: the owner may edit items in the heap, and the item isn't held by
    /// another person's agent ([`CopyOutcome::Held`]). Only the poll writes `from_jira` links, under the job's lease, so
    /// the Jira comment isn't checked for a link again here; the unique index backs it.
    pub(crate) async fn copy_jira_comment(
        &self,
        owner: UserId,
        item_id: ItemId,
        issue_key: &str,
        jira_comment: &jira::JiraComment,
    ) -> Result<CopyOutcome, ServiceError> {
        let principal = Principal {
            user_id: owner,
            run: None,
            review: None,
            source: Some(AuditSource::Jira),
        };
        let author = jira_comment
            .author
            .as_ref()
            .and_then(|author| author.display_name.as_deref())
            .map_or("Unknown", str::trim);
        let text = jira_comment
            .body
            .as_ref()
            .map(jira::adf_to_markdown)
            .unwrap_or_default();
        // NUL can't be stored on Postgres, and the body parse refuses it.
        let body = format!("**From Jira, {author}** ({issue_key}):\n\n{text}").replace('\0', "");
        let body = match CommentBody::parse(&cut_body(&body)) {
            Ok(body) => body,
            Err(error) => return Ok(CopyOutcome::Rejected(error.to_string())),
        };

        self.write_owner_comment(principal, item_id, body, Some(&jira_comment.id), issue_key)
            .await
    }

    /// Writes the comment of the sync's owner (`principal`) saying that a description edited in Jira wasn't applied,
    /// because of `reason`: "**Jira description edited** (<issue key>), not applied because <reason>:", then
    /// `jira_text`, cut to [`CommentBody::MAX_CHARS`] characters like a copied comment. Not linked to a Jira comment.
    /// Checked like [`Self::copy_jira_comment`], and says the same ([`CopyOutcome`]).
    pub(crate) async fn post_jira_description_conflict(
        &self,
        owner: UserId,
        item_id: ItemId,
        issue_key: &str,
        reason: &str,
        jira_text: &str,
    ) -> Result<CopyOutcome, ServiceError> {
        let principal = Principal {
            user_id: owner,
            run: None,
            review: None,
            source: Some(AuditSource::Jira),
        };
        let body =
            format!("**Jira description edited** ({issue_key}), not applied because {reason}:\n\n{jira_text}")
                .replace('\0', "");
        let body = match CommentBody::parse(&cut_body(&body)) {
            Ok(body) => body,
            Err(error) => return Ok(CopyOutcome::Rejected(error.to_string())),
        };
        self.write_owner_comment(principal, item_id, body, None, issue_key).await
    }

    /// Adds `body` to `item_id` as a comment by `principal`, the sync's owner, in one transaction with its audit entry
    /// and, when `jira_comment_id` is given, its link to that Jira comment.
    async fn write_owner_comment(
        &self,
        principal: Principal,
        item_id: ItemId,
        body: CommentBody,
        jira_comment_id: Option<&str>,
        issue_key: &str,
    ) -> Result<CopyOutcome, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::items::find_item(&txn, item_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let access = match authorize_heap_write(&txn, principal, found.heap_id, Permission::EditItems).await {
            Ok(access) => access,
            Err(error @ ServiceError::HeapArchived { .. }) => return Ok(CopyOutcome::Rejected(error.to_string())),
            Err(error) => return Err(error),
        };
        match ensure_not_held(&txn, principal, &found).await {
            Ok(()) => {}
            Err(ServiceError::ItemHeld { .. }) => return Ok(CopyOutcome::Held),
            Err(error) => return Err(error),
        }
        let item = find_item_locking_in(&txn, item_id, access.heap.id, found.version).await?;
        let now = self.now();
        let comment = match self
            .write_comment(&txn, &access.heap, principal, &item, body, now)
            .await
        {
            Ok(comment) => comment,
            Err(ServiceError::Comment(CommentError::TooMany { .. })) => return Ok(CopyOutcome::Full),
            Err(error) => return Err(error),
        };
        if let Some(jira_comment_id) = jira_comment_id {
            store::jira_comments::insert_comment_link(
                &txn,
                comment.id,
                jira_comment_id,
                CommentDirection::FromJira,
                now,
            )
            .await?;
        }
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(item_id = %item_id, comment = comment.number.get(), %issue_key, "Jira comment written");
        Ok(CopyOutcome::Copied)
    }
}

/// `text` cut to [`CommentBody::MAX_CHARS`] characters on a character boundary, the last one `…` when it was cut.
fn cut_body(text: &str) -> String {
    match text.char_indices().nth(CommentBody::MAX_CHARS) {
        None => text.to_owned(),
        Some(_) => {
            let end = text
                .char_indices()
                .nth(CommentBody::MAX_CHARS - 1)
                .map_or(text.len(), |(end, _)| end);
            format!("{}…", &text[..end])
        }
    }
}
