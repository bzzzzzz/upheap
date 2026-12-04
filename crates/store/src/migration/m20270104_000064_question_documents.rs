//! Questions that point at a document: `item_questions.document_number` and, on a document review, the
//! `document_version` it asks about.
//!
//! Both columns are nullable and no row needs a backfill: an existing question reads as without a document. The
//! number isn't a foreign key: a document is named by its item and its number, as in a document link.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum ItemQuestions {
    Table,
    DocumentNumber,
    DocumentVersion,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(ItemQuestions::Table)
                    .add_column(ColumnDef::new(ItemQuestions::DocumentNumber).integer().null())
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(ItemQuestions::Table)
                    .add_column(ColumnDef::new(ItemQuestions::DocumentVersion).integer().null())
                    .to_owned(),
            )
            .await
    }
}
