//! Documents of an item: Markdown an agent publishes for the team, in three append-only tables. A row is never
//! changed or deleted, so none has a `version` column.
//!
//! `item_documents.number` and `document_versions.number` are given when the row is added and never change or repeat;
//! the unique indexes back the service's numbering under the heap lock. A document's creator and time are its first
//! version's, so the document row doesn't repeat them. A version's `source` may be megabytes, so it is `MEDIUMTEXT`
//! on MySQL (see `m20261122_000019_long_text_on_mysql`).
//!
//! `document_blocks` stores where each top-level block of a version's source starts and ends, and its key, rather
//! than splitting the source again on every read: a Markdown parser upgrade must never move a comment's anchor, and
//! an anchor is a block's key.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, char_len, integer, string_len, text};
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum ItemDocuments {
    Table,
    Id,
    ItemId,
    Number,
}

#[derive(DeriveIden)]
enum DocumentVersions {
    Table,
    Id,
    DocumentId,
    Number,
    Title,
    Source,
    CreatedBy,
    CreatedAt,
    RunId,
}

#[derive(DeriveIden)]
enum DocumentBlocks {
    Table,
    VersionId,
    Place,
    Kind,
    StartOffset,
    EndOffset,
    Key,
}

#[derive(DeriveIden)]
enum Items {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum Users {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum ItemRuns {
    Table,
    Id,
}

/// The column with its nullability, which `MODIFY` must state again.
const MYSQL_LONG_TEXT: &str = "ALTER TABLE document_versions MODIFY source MEDIUMTEXT NOT NULL";

fn restrict(
    name: &str,
    from: (impl Iden + 'static, impl Iden + 'static),
    to: (impl Iden + 'static, impl Iden + 'static),
) -> ForeignKeyCreateStatement {
    ForeignKey::create()
        .name(name)
        .from(from.0, from.1)
        .to(to.0, to.1)
        .on_delete(ForeignKeyAction::Restrict)
        .on_update(ForeignKeyAction::Restrict)
        .to_owned()
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(ItemDocuments::Table)
                    .col(char_len(ItemDocuments::Id, ID_LEN).primary_key())
                    .col(char_len(ItemDocuments::ItemId, ID_LEN))
                    .col(integer(ItemDocuments::Number))
                    .foreign_key(&mut restrict(
                        "fk_item_documents_item",
                        (ItemDocuments::Table, ItemDocuments::ItemId),
                        (Items::Table, Items::Id),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_item_documents_number")
                    .table(ItemDocuments::Table)
                    .col(ItemDocuments::ItemId)
                    .col(ItemDocuments::Number)
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(DocumentVersions::Table)
                    .col(char_len(DocumentVersions::Id, ID_LEN).primary_key())
                    .col(char_len(DocumentVersions::DocumentId, ID_LEN))
                    .col(integer(DocumentVersions::Number))
                    .col(string_len(DocumentVersions::Title, 300))
                    .col(text(DocumentVersions::Source))
                    .col(char_len(DocumentVersions::CreatedBy, ID_LEN))
                    .col(big_integer(DocumentVersions::CreatedAt))
                    .col(ColumnDef::new(DocumentVersions::RunId).char_len(ID_LEN).null())
                    .foreign_key(&mut restrict(
                        "fk_document_versions_document",
                        (DocumentVersions::Table, DocumentVersions::DocumentId),
                        (ItemDocuments::Table, ItemDocuments::Id),
                    ))
                    .foreign_key(&mut restrict(
                        "fk_document_versions_created_by",
                        (DocumentVersions::Table, DocumentVersions::CreatedBy),
                        (Users::Table, Users::Id),
                    ))
                    .foreign_key(&mut restrict(
                        "fk_document_versions_run",
                        (DocumentVersions::Table, DocumentVersions::RunId),
                        (ItemRuns::Table, ItemRuns::Id),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_document_versions_number")
                    .table(DocumentVersions::Table)
                    .col(DocumentVersions::DocumentId)
                    .col(DocumentVersions::Number)
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(DocumentBlocks::Table)
                    .col(char_len(DocumentBlocks::VersionId, ID_LEN))
                    .col(integer(DocumentBlocks::Place))
                    .col(string_len(DocumentBlocks::Kind, 16))
                    .col(integer(DocumentBlocks::StartOffset))
                    .col(integer(DocumentBlocks::EndOffset))
                    .col(string_len(DocumentBlocks::Key, 32))
                    .primary_key(
                        Index::create()
                            .col(DocumentBlocks::VersionId)
                            .col(DocumentBlocks::Place),
                    )
                    .foreign_key(&mut restrict(
                        "fk_document_blocks_version",
                        (DocumentBlocks::Table, DocumentBlocks::VersionId),
                        (DocumentVersions::Table, DocumentVersions::Id),
                    ))
                    .to_owned(),
            )
            .await?;
        if manager.get_database_backend() == DbBackend::MySql {
            manager.get_connection().execute_unprepared(MYSQL_LONG_TEXT).await?;
        }
        Ok(())
    }
}
