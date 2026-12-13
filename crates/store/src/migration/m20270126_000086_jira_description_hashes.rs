//! What the Jira sync needs to tell a description edited in Jira from one it wrote itself: the hash of the Jira text
//! (the description without the generated section) as Jira returned it after the sync's write, and the hash of the
//! item's context at that write.
//!
//! Both columns are nullable and old rows keep `NULL`: an edit to such an issue isn't noticed until the sync next
//! writes its description.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::string_len_null;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraIssueLinks {
    Table,
    JiraTextHash,
    ContextHash,
}

/// A SHA-256 in lowercase hex.
const HASH_LEN: u32 = 64;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // One statement per column: SQLite takes only one `ADD COLUMN` at a time.
        manager
            .alter_table(
                Table::alter()
                    .table(JiraIssueLinks::Table)
                    .add_column(string_len_null(JiraIssueLinks::JiraTextHash, HASH_LEN))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(JiraIssueLinks::Table)
                    .add_column(string_len_null(JiraIssueLinks::ContextHash, HASH_LEN))
                    .to_owned(),
            )
            .await
    }
}
