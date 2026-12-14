//! Whether an outbox row was queued in bulk (`jira_outbox.bulk`); the column is not null and old rows get `false`.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraOutbox {
    Table,
    Bulk,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(JiraOutbox::Table)
                    .add_column(ColumnDef::new(JiraOutbox::Bulk).boolean().not_null().default(false))
                    .to_owned(),
            )
            .await
    }
}
