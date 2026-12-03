//! A person's agent heaps (`agent_heaps`): the heaps their agent takes work from. One row per person and heap, with
//! `added_at` and, once the heap was taken out, `removed_at`. A row is never deleted, since the project deletes
//! nothing a person made: taking a heap out sets `removed_at`, and adding it again clears it and sets `added_at`.
//! Rows outlive a team membership, so the set is the same when the person rejoins.
//!
//! The migration fills the table in the same step: for each distinct person and heap where the person opened a turn
//! that is still open (`item_turns.opened_by`, the heap through the turn's item), one row added at the migration's
//! time. A turn with no recorded opener adds nothing.

use std::time::{SystemTime, UNIX_EPOCH};

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, big_integer_null, char_len};

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum AgentHeaps {
    Table,
    UserId,
    HeapId,
    AddedAt,
    RemovedAt,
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
                    .table(AgentHeaps::Table)
                    .col(char_len(AgentHeaps::UserId, ID_LEN))
                    .col(char_len(AgentHeaps::HeapId, ID_LEN))
                    .col(big_integer(AgentHeaps::AddedAt))
                    .col(big_integer_null(AgentHeaps::RemovedAt))
                    .primary_key(Index::create().col(AgentHeaps::UserId).col(AgentHeaps::HeapId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_agent_heaps_user")
                            .from(AgentHeaps::Table, AgentHeaps::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_agent_heaps_heap")
                            .from(AgentHeaps::Table, AgentHeaps::HeapId)
                            .to(Heaps::Table, Heaps::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| DbErr::Custom(e.to_string()))?
            .as_millis();
        manager
            .get_connection()
            .execute_unprepared(&format!(
                "INSERT INTO agent_heaps (user_id, heap_id, added_at) \
                 SELECT DISTINCT item_turns.opened_by, items.heap_id, {now} \
                 FROM item_turns JOIN items ON items.id = item_turns.item_id \
                 WHERE item_turns.ended_at IS NULL AND item_turns.opened_by IS NOT NULL"
            ))
            .await?;
        Ok(())
    }
}
