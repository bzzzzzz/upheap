//! Revokes every invite link that still works and was made at or before a removal from its team while it worked.
//! Since removing a member began revoking the team's working links, such a link can't exist; before that, a check
//! on each join kept the removed person out instead, and that check is gone. So a link from an older version that
//! outlived a removal is revoked here, as the removal would have done: at the moment of the earliest such removal
//! and by the admin who made it. No audit entry is written; the removal's own entry is in the log.
//!
//! A tie, a link made in the same millisecond as a removal, is revoked: the order can't be told, and an admin can
//! make a new link. A link already past its week stays ended.

use std::time::{SystemTime, UNIX_EPOCH};

use sea_orm_migration::prelude::*;

/// A link's week, in milliseconds (`domain::invite_link::INVITE_LINK_LIFETIME`, which the store can't name).
const LINK_LIFETIME_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| DbErr::Migration(format!("the clock is before 1970: {error}")))?
            .as_millis();
        // The removals that came while the link worked, earliest first.
        let removals = format!(
            "FROM audit_log a WHERE a.team_id = invite_links.team_id AND a.action = 'member_removed' \
             AND a.created_at >= invite_links.created_at \
             AND a.created_at < invite_links.created_at + {LINK_LIFETIME_MS}"
        );
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "UPDATE invite_links SET \
                 revoked_at = (SELECT a.created_at {removals} ORDER BY a.created_at, a.id LIMIT 1), \
                 revoked_by = (SELECT a.actor_user_id {removals} ORDER BY a.created_at, a.id LIMIT 1), \
                 version = version + 1 \
                 WHERE revoked_at IS NULL AND created_at + {LINK_LIFETIME_MS} > {now} \
                 AND EXISTS (SELECT 1 {removals})"
            ))
            .await?;
        Ok(())
    }
}
