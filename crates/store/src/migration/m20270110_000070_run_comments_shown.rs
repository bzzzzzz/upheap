//! The highest comment number a run has been shown (`item_runs.comments_shown`). A run in flight at the upgrade has
//! been shown the comments its item has now, so it isn't handed old comments as if they were new corrections.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    CommentsShown,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(ItemRuns::Table)
                    .add_column(ColumnDef::new(ItemRuns::CommentsShown).integer().not_null().default(0))
                    .to_owned(),
            )
            .await?;
        manager
            .get_connection()
            .execute_unprepared(
                "UPDATE item_runs SET comments_shown = COALESCE((SELECT MAX(item_comments.number) \
                 FROM item_comments WHERE item_comments.item_id = item_runs.item_id), 0)",
            )
            .await?;
        Ok(())
    }
}
