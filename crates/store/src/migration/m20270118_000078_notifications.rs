//! What the app tells a person (`notifications`): one row per notification, for the person it is meant for, kept
//! after they mark it seen. `kind` says what it tells and the nullable subject columns (`team_id`, `actor_id`) hold
//! what that kind refers to, so a later kind adds a value and maybe a column, not a table. The first kind is
//! `team_added`: an admin added the person to a team.
//!
//! Nothing is filled in: no one was told of an add before this. As the other tables do, it refers to `users` and
//! `teams` with restricting foreign keys.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, big_integer_null, char_len, char_len_null, string_len};

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum Notifications {
    Table,
    Id,
    UserId,
    Kind,
    TeamId,
    ActorId,
    CreatedAt,
    AcknowledgedAt,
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
                    .table(Notifications::Table)
                    .col(char_len(Notifications::Id, ID_LEN).primary_key())
                    .col(char_len(Notifications::UserId, ID_LEN))
                    .col(string_len(Notifications::Kind, 32))
                    .col(char_len_null(Notifications::TeamId, ID_LEN))
                    .col(char_len_null(Notifications::ActorId, ID_LEN))
                    .col(big_integer(Notifications::CreatedAt))
                    .col(big_integer_null(Notifications::AcknowledgedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_notifications_user")
                            .from(Notifications::Table, Notifications::UserId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_notifications_team")
                            .from(Notifications::Table, Notifications::TeamId)
                            .to(Teams::Table, Teams::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_notifications_actor")
                            .from(Notifications::Table, Notifications::ActorId)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        // Serves the count of a person's unacknowledged rows and the list of their latest.
        manager
            .create_index(
                Index::create()
                    .name("idx_notifications_user_acknowledged")
                    .table(Notifications::Table)
                    .col(Notifications::UserId)
                    .col(Notifications::AcknowledgedAt)
                    .to_owned(),
            )
            .await
    }
}
