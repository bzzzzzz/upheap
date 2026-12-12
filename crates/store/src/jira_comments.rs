//! Which Upheap comment is which Jira comment, and which way it went, so a comment is never sent back to the side it
//! came from. A comment has at most one link, and so has a Jira comment. Links are never deleted.

use std::collections::HashSet;

use domain::{CommentId, Timestamp};
use sea_orm::{ActiveValue::Set, ColumnTrait, ConnectionTrait, EntityTrait, QueryFilter};

use crate::StoreError;
use crate::codes::{IN_LIST_CHUNK, RowReader, id_to_db};
use crate::entities::jira_comment_links;

/// Which way a comment was copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentDirection {
    /// An Upheap comment sent to Jira.
    ToJira,
    /// A Jira comment copied to Upheap.
    FromJira,
}

impl CommentDirection {
    const fn code(self) -> &'static str {
        match self {
            Self::ToJira => "to_jira",
            Self::FromJira => "from_jira",
        }
    }
}

/// Records that `comment_id` and the Jira comment `jira_comment_id` are the same comment, copied in `direction`.
pub async fn insert_comment_link(
    db: &impl ConnectionTrait,
    comment_id: CommentId,
    jira_comment_id: &str,
    direction: CommentDirection,
    now: Timestamp,
) -> Result<(), StoreError> {
    jira_comment_links::Entity::insert(jira_comment_links::ActiveModel {
        comment_id: Set(id_to_db(comment_id.as_uuid())),
        jira_comment_id: Set(jira_comment_id.to_owned()),
        direction: Set(direction.code().to_owned()),
        created_at: Set(now.as_millis()),
    })
    .exec_without_returning(db)
    .await?;
    Ok(())
}

/// Those of `comment_ids` that have a link, in either direction.
pub async fn list_linked_comments(
    db: &impl ConnectionTrait,
    comment_ids: &[CommentId],
) -> Result<HashSet<CommentId>, StoreError> {
    let mut linked = HashSet::new();
    for chunk in comment_ids.chunks(IN_LIST_CHUNK) {
        let rows = jira_comment_links::Entity::find()
            .filter(jira_comment_links::Column::CommentId.is_in(chunk.iter().map(|id| id_to_db(id.as_uuid()))))
            .all(db)
            .await?;
        for row in rows {
            let read = RowReader {
                table: "jira_comment_links",
                id: &row.comment_id,
            };
            linked.insert(CommentId::from_uuid(read.uuid(&row.comment_id)?));
        }
    }
    Ok(linked)
}

/// Those of `jira_comment_ids` that have a link, in either direction.
pub async fn list_linked_jira_comments(
    db: &impl ConnectionTrait,
    jira_comment_ids: &[String],
) -> Result<HashSet<String>, StoreError> {
    let mut linked = HashSet::new();
    for chunk in jira_comment_ids.chunks(IN_LIST_CHUNK) {
        let rows = jira_comment_links::Entity::find()
            .filter(jira_comment_links::Column::JiraCommentId.is_in(chunk.iter().cloned()))
            .all(db)
            .await?;
        linked.extend(rows.into_iter().map(|row| row.jira_comment_id));
    }
    Ok(linked)
}
