//! What the Jira sync's remaining fields need: a link's priority map (JSON text, overrides only) and the time zone
//! its dates are written in, and where an audit entry came from (`audit_log.source`).
//!
//! All three columns are nullable and old rows keep `NULL`: a link then has no map and writes dates in UTC, and an
//! entry reads as made in the app.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{string_len_null, text_null};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraHeapLinks {
    Table,
    PriorityMap,
    TimeZone,
}

#[derive(DeriveIden)]
enum AuditLog {
    Table,
    Source,
}

const TIME_ZONE_LEN: u32 = 64;
const SOURCE_LEN: u32 = 16;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // One statement per column: SQLite takes only one `ADD COLUMN` at a time.
        manager
            .alter_table(
                Table::alter()
                    .table(JiraHeapLinks::Table)
                    .add_column(text_null(JiraHeapLinks::PriorityMap))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(JiraHeapLinks::Table)
                    .add_column(string_len_null(JiraHeapLinks::TimeZone, TIME_ZONE_LEN))
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(AuditLog::Table)
                    .add_column(string_len_null(AuditLog::Source, SOURCE_LEN))
                    .to_owned(),
            )
            .await
    }
}
