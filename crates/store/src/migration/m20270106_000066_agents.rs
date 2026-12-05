//! A person's agents (`agents`), one per person and name, and the heaps each takes work from besides the person's
//! default set (`agent_own_heaps`), and the agent that claimed a run (`item_runs.agent_id`).
//!
//! Nothing is filled in: runs made before this have no agent, and the default set stays in `agent_heaps`. On MySQL
//! the name compares exactly (as email addresses do), so `Laptop` and `laptop` are two agents there as on the other
//! databases. As in the comment runs migration, SQLite gets the foreign key on the added column itself, since it
//! can't add a constraint to an existing table, and MySQL and Postgres get a named constraint.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, big_integer_null, char_len, string_len};
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;
const NAME_LEN: u32 = 64;

#[derive(DeriveIden)]
enum Agents {
    Table,
    Id,
    UserId,
    Name,
    CreatedAt,
    LastClaimAt,
}

#[derive(DeriveIden)]
enum AgentOwnHeaps {
    Table,
    AgentId,
    HeapId,
    AddedAt,
    RemovedAt,
}

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    AgentId,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum Heaps {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(Agents::Table)
                    .col(char_len(Agents::Id, ID_LEN).primary_key())
                    .col(char_len(Agents::UserId, ID_LEN))
                    .col(string_len(Agents::Name, NAME_LEN))
                    .col(big_integer(Agents::CreatedAt))
                    .col(big_integer_null(Agents::LastClaimAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_agents_user")
                            .from(Agents::Table, Agents::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        if manager.get_database_backend() == DbBackend::MySql {
            manager
                .get_connection()
                .execute_unprepared(
                    "ALTER TABLE agents MODIFY name varchar(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL",
                )
                .await?;
        }
        manager
            .create_index(
                Index::create()
                    .name("idx_agents_user_name")
                    .table(Agents::Table)
                    .col(Agents::UserId)
                    .col(Agents::Name)
                    .unique()
                    .to_owned(),
            )
            .await?;

        manager
            .create_table(
                Table::create()
                    .table(AgentOwnHeaps::Table)
                    .col(char_len(AgentOwnHeaps::AgentId, ID_LEN))
                    .col(char_len(AgentOwnHeaps::HeapId, ID_LEN))
                    .col(big_integer(AgentOwnHeaps::AddedAt))
                    .col(big_integer_null(AgentOwnHeaps::RemovedAt))
                    .primary_key(Index::create().col(AgentOwnHeaps::AgentId).col(AgentOwnHeaps::HeapId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_agent_own_heaps_agent")
                            .from(AgentOwnHeaps::Table, AgentOwnHeaps::AgentId)
                            .to(Agents::Table, Agents::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_agent_own_heaps_heap")
                            .from(AgentOwnHeaps::Table, AgentOwnHeaps::HeapId)
                            .to(Heaps::Table, Heaps::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        if manager.get_database_backend() == DbBackend::Sqlite {
            manager
                .get_connection()
                .execute_unprepared(
                    "ALTER TABLE item_runs ADD COLUMN agent_id char(36) NULL \
                     REFERENCES agents (id) ON DELETE RESTRICT ON UPDATE RESTRICT",
                )
                .await?;
            Ok(())
        } else {
            manager
                .alter_table(
                    Table::alter()
                        .table(ItemRuns::Table)
                        .add_column(ColumnDef::new(ItemRuns::AgentId).char_len(ID_LEN).null())
                        .add_foreign_key(
                            TableForeignKey::new()
                                .name("fk_item_runs_agent")
                                .from_tbl(ItemRuns::Table)
                                .from_col(ItemRuns::AgentId)
                                .to_tbl(Agents::Table)
                                .to_col(Agents::Id)
                                .on_delete(ForeignKeyAction::Restrict)
                                .on_update(ForeignKeyAction::Restrict),
                        )
                        .to_owned(),
                )
                .await
        }
    }
}
