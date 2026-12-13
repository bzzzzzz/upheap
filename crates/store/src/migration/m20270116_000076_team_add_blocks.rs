//! A person's block on a team adding them (`team_add_blocks`): one row per team and person, made when they leave
//! the team and ask it not to add them again. It outlives the membership.
//!
//! Nothing is filled in: no one has blocked a team before this. As the other tables do, it refers to `teams` and
//! `users` with restricting foreign keys.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, char_len};

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum TeamAddBlocks {
    Table,
    TeamId,
    UserId,
    CreatedAt,
}

#[derive(DeriveIden)]
enum Teams {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(TeamAddBlocks::Table)
                    .col(char_len(TeamAddBlocks::TeamId, ID_LEN))
                    .col(char_len(TeamAddBlocks::UserId, ID_LEN))
                    .col(big_integer(TeamAddBlocks::CreatedAt))
                    .primary_key(Index::create().col(TeamAddBlocks::TeamId).col(TeamAddBlocks::UserId))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_team_add_blocks_team")
                            .from(TeamAddBlocks::Table, TeamAddBlocks::TeamId)
                            .to(Teams::Table, Teams::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_team_add_blocks_user")
                            .from(TeamAddBlocks::Table, TeamAddBlocks::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await
    }
}
