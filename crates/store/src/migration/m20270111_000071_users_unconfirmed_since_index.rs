//! An index on `users.unconfirmed_since`, so finding the accounts that never confirmed doesn't read every user.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum Users {
    Table,
    UnconfirmedSince,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("idx_users_unconfirmed_since")
                    .table(Users::Table)
                    .col(Users::UnconfirmedSince)
                    .to_owned(),
            )
            .await
    }
}
