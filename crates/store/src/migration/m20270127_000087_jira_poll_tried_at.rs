//! When a poll that did something last started on a link (`jira_heap_links.poll_tried_at`), which orders the links
//! a poll visits. The time the polls got to (`polled_at`) can stay behind for a long while (a comment waiting on a
//! held item), so it can't order them without the same link going first every tick.
//!
//! The column is nullable and old rows keep `NULL`: such a link is visited as one never tried.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::big_integer_null;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraHeapLinks {
    Table,
    PollTriedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(JiraHeapLinks::Table)
                    .add_column(big_integer_null(JiraHeapLinks::PollTriedAt))
                    .to_owned(),
            )
            .await
    }
}
