//! How a person opens items from a list (`users.item_opening`): `pane` or `full_screen`. Existing users open them in
//! the pane.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum Users {
    Table,
    ItemOpening,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(Users::Table)
                    .add_column(
                        ColumnDef::new(Users::ItemOpening)
                            .string_len(16)
                            .not_null()
                            .default("pane"),
                    )
                    .to_owned(),
            )
            .await
    }
}
