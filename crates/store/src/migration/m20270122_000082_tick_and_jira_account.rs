//! The scheduled tick's job leases (`tick_jobs`) and the last check of the configured Jira account (`jira_account`).
//!
//! A job's row is inserted by the migration that adds the job, with a lease that has already ended, so running a job
//! only ever updates it. Both tables are new, so no existing data is touched.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, string_len, string_len_null, text_null};

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum TickJobs {
    Table,
    Name,
    LeasedUntil,
}

#[derive(DeriveIden)]
enum JiraAccount {
    Table,
    Site,
    Status,
    CheckedAt,
    AccountId,
    DisplayName,
    Message,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(TickJobs::Table)
                    .col(string_len(TickJobs::Name, 64).primary_key())
                    .col(big_integer(TickJobs::LeasedUntil))
                    .to_owned(),
            )
            .await?;
        manager
            .exec_stmt(
                Query::insert()
                    .into_table(TickJobs::Table)
                    .columns([TickJobs::Name, TickJobs::LeasedUntil])
                    .values_panic(["jira".into(), 0_i64.into()])
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(JiraAccount::Table)
                    .col(string_len(JiraAccount::Site, 255).primary_key())
                    .col(string_len(JiraAccount::Status, 16))
                    .col(big_integer(JiraAccount::CheckedAt))
                    .col(string_len_null(JiraAccount::AccountId, 128))
                    .col(string_len_null(JiraAccount::DisplayName, 255))
                    .col(text_null(JiraAccount::Message))
                    .to_owned(),
            )
            .await
    }
}
