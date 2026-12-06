//! The heap's named links (`heaps.links`).
//!
//! A JSON list of `{"name", "url"}` in the order saved, `NULL` when the heap has none: MySQL can't give a `TEXT`
//! column a default, so the column is nullable and the store reads `NULL` as an empty list. Existing heaps have no
//! links.

use sea_orm_migration::prelude::*;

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
            .await
    }
}
