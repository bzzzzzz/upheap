//! The heap's named links (`heaps.links`).
//!
//! A JSON list of `{"name", "url"}` in the order saved, `NULL` when the heap has none: MySQL can't give a `TEXT`
//! column a default, so the column is nullable and the store reads `NULL` as an empty list. Existing heaps have no
//! links. The list has no cap, so the column is `MEDIUMTEXT` on MySQL, as a `TEXT` there holds 64 KB (see
//! `m20261122_000019_long_text_on_mysql`).

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

const MYSQL_LONG_TEXT: &str = "ALTER TABLE heaps MODIFY links MEDIUMTEXT NULL";

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum Heaps {
    Table,
    Links,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(Heaps::Table)
                    .add_column(ColumnDef::new(Heaps::Links).text().null())
                    .to_owned(),
            )
            .await?;
        if manager.get_database_backend() == DbBackend::MySql {
            manager.get_connection().execute_unprepared(MYSQL_LONG_TEXT).await?;
        }
        Ok(())
    }
}
