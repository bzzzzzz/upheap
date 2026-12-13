//! A heap's place in the heap tree: `heaps.parent_id`, the heap it sits under, and `heaps.archived_with_id`, the heap
//! whose archiving archived it too. Both are `NULL` for existing rows: every heap is at the top, and every archived one
//! was archived on its own. As in the default heap migration, SQLite gets the foreign keys on the added columns
//! themselves, since it can't add a constraint to an existing table, and MySQL and Postgres get named constraints.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden, Clone, Copy)]
enum Heaps {
    Table,
    Id,
    ParentId,
    ArchivedWithId,
}

const ID_LEN: u32 = 36;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Sqlite {
            for column in ["parent_id", "archived_with_id"] {
                manager
                    .get_connection()
                    .execute_unprepared(&format!(
                        "ALTER TABLE heaps ADD COLUMN {column} char(36) NULL \
                         REFERENCES heaps (id) ON DELETE RESTRICT ON UPDATE RESTRICT"
                    ))
                    .await?;
            }
        } else {
            for (column, name) in [
                (Heaps::ParentId, "fk_heaps_parent"),
                (Heaps::ArchivedWithId, "fk_heaps_archived_with"),
            ] {
                manager
                    .alter_table(
                        Table::alter()
                            .table(Heaps::Table)
                            .add_column(ColumnDef::new(column).char_len(ID_LEN).null())
                            .add_foreign_key(
                                TableForeignKey::new()
                                    .name(name)
                                    .from_tbl(Heaps::Table)
                                    .from_col(column)
                                    .to_tbl(Heaps::Table)
                                    .to_col(Heaps::Id)
                                    .on_delete(ForeignKeyAction::Restrict)
                                    .on_update(ForeignKeyAction::Restrict),
                            )
                            .to_owned(),
                    )
                    .await?;
            }
        }
        Ok(())
    }
}
