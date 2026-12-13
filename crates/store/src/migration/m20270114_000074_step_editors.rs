//! Who last changed each step's title or context and the run they did it in (`item_steps.edited_by` and
//! `item_steps.edited_run_id`), so an agent's brief can mark a step by who last wrote its words, not only who added it.
//!
//! Steps not edited since this have no editor: both columns stay `NULL`, and such a step is marked by who added it.
//! As in the step authors migration, SQLite gets the foreign keys on the added columns themselves, and MySQL and
//! Postgres get named constraints.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemSteps {
    Table,
    EditedBy,
    EditedRunId,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    Id,
}

const ID_LEN: u32 = 36;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        if manager.get_database_backend() == DbBackend::Sqlite {
            let db = manager.get_connection();
            for statement in [
                "ALTER TABLE item_steps ADD COLUMN edited_by char(36) NULL \
                 REFERENCES users (id) ON DELETE RESTRICT ON UPDATE RESTRICT",
                "ALTER TABLE item_steps ADD COLUMN edited_run_id char(36) NULL \
                 REFERENCES item_runs (id) ON DELETE RESTRICT ON UPDATE RESTRICT",
            ] {
                db.execute_unprepared(statement).await?;
            }
        } else {
            manager
                .alter_table(
                    Table::alter()
                        .table(ItemSteps::Table)
                        .add_column(ColumnDef::new(ItemSteps::EditedBy).char_len(ID_LEN).null())
                        .add_column(ColumnDef::new(ItemSteps::EditedRunId).char_len(ID_LEN).null())
                        .add_foreign_key(
                            TableForeignKey::new()
                                .name("fk_item_steps_editor")
                                .from_tbl(ItemSteps::Table)
                                .from_col(ItemSteps::EditedBy)
                                .to_tbl(Users::Table)
                                .to_col(Users::Id)
                                .on_delete(ForeignKeyAction::Restrict)
                                .on_update(ForeignKeyAction::Restrict),
                        )
                        .add_foreign_key(
                            TableForeignKey::new()
                                .name("fk_item_steps_edit_run")
                                .from_tbl(ItemSteps::Table)
                                .from_col(ItemSteps::EditedRunId)
                                .to_tbl(ItemRuns::Table)
                                .to_col(ItemRuns::Id)
                                .on_delete(ForeignKeyAction::Restrict)
                                .on_update(ForeignKeyAction::Restrict),
                        )
                        .to_owned(),
                )
                .await?;
        }
        Ok(())
    }
}
