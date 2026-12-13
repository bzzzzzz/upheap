//! When the provider last signed the person in in the browser (`signed_in_at`), on authorization codes and token
//! families. A provider account's command-line sign-in ends 90 days after it, not after the code exchange, so a
//! web session that approves one can't start a longer sign-in than the provider vouched for. Rows made before this
//! count from their own start, as they did.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum OauthAuthCodes {
    Table,
    SignedInAt,
}

#[derive(DeriveIden)]
enum OauthTokenFamilies {
    Table,
    SignedInAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(OauthAuthCodes::Table)
                    .add_column(
                        ColumnDef::new(OauthAuthCodes::SignedInAt)
                            .big_integer()
                            .not_null()
                            .default(0),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(OauthTokenFamilies::Table)
                    .add_column(
                        ColumnDef::new(OauthTokenFamilies::SignedInAt)
                            .big_integer()
                            .not_null()
                            .default(0),
                    )
                    .to_owned(),
            )
            .await?;
        let db = manager.get_connection();
        db.execute_unprepared("UPDATE oauth_auth_codes SET signed_in_at = created_at")
            .await?;
        db.execute_unprepared("UPDATE oauth_token_families SET signed_in_at = created_at")
            .await?;
        Ok(())
    }
}
