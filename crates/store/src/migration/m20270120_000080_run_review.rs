//! A review of a run that ended (`item_runs.review_*`): when it started and ended, what it cost, the model, why it
//! failed and the links it left. The review lives on the run's row: a run has at most one.
//!
//! `NULL` for every run, since none was reviewed before this, so no row needs a backfill. `review_failure` and
//! `review_links` (a JSON list) may exceed MySQL's `TEXT`, so they follow the long-text pattern of
//! `m20261126_000023_item_runs`.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer_null, string_len_null, text_null};
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    ReviewStartedAt,
    ReviewEndedAt,
    ReviewCostMicroUsd,
    ReviewModel,
    ReviewFailure,
    ReviewLinks,
}

const MODEL_LEN: u32 = 100;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // One statement per column: SQLite takes only one `ADD COLUMN` at a time.
        let columns = [
            big_integer_null(ItemRuns::ReviewStartedAt),
            big_integer_null(ItemRuns::ReviewEndedAt),
            big_integer_null(ItemRuns::ReviewCostMicroUsd),
            string_len_null(ItemRuns::ReviewModel, MODEL_LEN),
            text_null(ItemRuns::ReviewFailure),
            text_null(ItemRuns::ReviewLinks),
        ];
        for column in columns {
            manager
                .alter_table(Table::alter().table(ItemRuns::Table).add_column(column).to_owned())
                .await?;
        }
        if manager.get_database_backend() == DbBackend::MySql {
            for column in ["review_failure", "review_links"] {
                manager
                    .get_connection()
                    .execute_unprepared(&format!("ALTER TABLE item_runs MODIFY {column} MEDIUMTEXT NULL"))
                    .await?;
            }
        }
        Ok(())
    }
}
