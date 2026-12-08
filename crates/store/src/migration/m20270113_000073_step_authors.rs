//! Who added each step and the run it was added in (`item_steps.created_by` and `item_steps.run_id`), so an agent's
//! brief can mark a step by its author as it marks a comment.
//!
//! Steps added before this have no author: both columns stay `NULL`, and a step with no author reads as an unknown
//! one, a teammate's. As in the comment runs migration, SQLite gets the foreign keys on the added columns themselves,
//! since it can't add a constraint to an existing table, and MySQL and Postgres get named constraints.

use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemSteps {
    Table,
    CreatedBy,
    RunId,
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
                "ALTER TABLE item_steps ADD COLUMN created_by char(36) NULL \
                 REFERENCES users (id) ON DELETE RESTRICT ON UPDATE RESTRICT",
                "ALTER TABLE item_steps ADD COLUMN run_id char(36) NULL \
                 REFERENCES item_runs (id) ON DELETE RESTRICT ON UPDATE RESTRICT",
            ] {
                db.execute_unprepared(statement).await?;
            }
        } else {
            manager
                .alter_table(
                    Table::alter()
                        .table(ItemSteps::Table)
                        .add_column(ColumnDef::new(ItemSteps::CreatedBy).char_len(ID_LEN).null())
                        .add_column(ColumnDef::new(ItemSteps::RunId).char_len(ID_LEN).null())
                        .add_foreign_key(
                            TableForeignKey::new()
                                .name("fk_item_steps_creator")
                                .from_tbl(ItemSteps::Table)
                                .from_col(ItemSteps::CreatedBy)
                                .to_tbl(Users::Table)
                                .to_col(Users::Id)
                                .on_delete(ForeignKeyAction::Restrict)
                                .on_update(ForeignKeyAction::Restrict),
                        )
                        .add_foreign_key(
                            TableForeignKey::new()
                                .name("fk_item_steps_run")
                                .from_tbl(ItemSteps::Table)
                                .from_col(ItemSteps::RunId)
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
