//! When the usage limit a run stopped at resets, and which window it is (`item_runs.limit_resets_at`, `limit_window`),
//! and an index on `item_runs (agent_id, end_kind, ended_at)` for reading an agent's last limited run.
//!
//! Both columns are `NULL` for every run stored before this migration, so no row needs a backfill. `item_runs.agent_id`
//! has no index on SQLite and Postgres, so without this one each read of the agents would scan the whole runs table.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer_null, string_len_null};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    LimitResetsAt,
    LimitWindow,
    AgentId,
    EndKind,
    EndedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // One statement per column: SQLite takes only one `ADD COLUMN` at a time.
        manager
            .alter_table(
                Table::alter()
                    .table(ItemRuns::Table)
                    .add_column(big_integer_null(ItemRuns::LimitResetsAt))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(ItemRuns::Table)
                    .add_column(string_len_null(ItemRuns::LimitWindow, 100))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("ix_item_runs_agent_end")
                    .table(ItemRuns::Table)
                    .col(ItemRuns::AgentId)
                    .col(ItemRuns::EndKind)
                    .col(ItemRuns::EndedAt)
                    .to_owned(),
            )
            .await
    }
}
