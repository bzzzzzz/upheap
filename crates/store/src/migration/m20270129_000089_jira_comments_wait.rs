//! Whether the Jira comments of an issue wait to be copied (`jira_issue_links.comments_wait`): its item is held by
//! another person's agent, or a copy failed. The poll sets it, retries the flagged issues at the start of each poll of
//! their heap's link, and clears it once their comments are copied, so the link's poll time can move past an issue
//! that waits.
//!
//! The column is not null and old rows get `false`. It has an index, so finding a heap's waiting issues on every poll
//! doesn't read every issue link of every heap: few rows are `true` at once.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraIssueLinks {
    Table,
    CommentsWait,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(JiraIssueLinks::Table)
                    .add_column(
                        ColumnDef::new(JiraIssueLinks::CommentsWait)
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_jira_issue_links_comments_wait")
                    .table(JiraIssueLinks::Table)
                    .col(JiraIssueLinks::CommentsWait)
                    .to_owned(),
            )
            .await
    }
}
