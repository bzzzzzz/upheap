//! The heap an item moved out of, on its row in the Jira outbox, so the push can leave a last comment on its issue.
//!
//! The column is nullable and has no foreign key (SQLite can't add one by `ALTER`); rows are short-lived, so none
//! is filled in.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::char_len_null;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum JiraOutbox {
    Table,
    MovedOutOf,
}

/// A UUID in text form.
const ID_LEN: u32 = 36;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(JiraOutbox::Table)
                    .add_column(char_len_null(JiraOutbox::MovedOutOf, ID_LEN))
                    .to_owned(),
            )
            .await
    }
}
