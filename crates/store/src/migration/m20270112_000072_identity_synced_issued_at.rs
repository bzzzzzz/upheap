//! When the newest ID token whose groups a sign-on proxy sign-in synced was issued (`user_identities.synced_issued_at`,
//! milliseconds since the Unix epoch), so an older token can't undo what a newer one synced. Existing identities have
//! none: their next sign-in syncs as before.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum UserIdentities {
    Table,
    SyncedIssuedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(UserIdentities::Table)
                    .add_column(ColumnDef::new(UserIdentities::SyncedIssuedAt).big_integer().null())
                    .to_owned(),
            )
            .await
    }
}
