//! Comments on documents: one append-only table. A row is never changed or deleted, so it has no `version` column.
//!
//! `number` is given when the comment is added, never changes or repeats, and counts within the document; the unique
//! index backs the service's numbering under the heap lock. `block_key` is a block's key in the version `version_id`
//! (`document_blocks.key`), kept as text rather than a reference because a key names the same text in every version
//! that has it. `reply_to` is the number of a thread's root, in the same document. `body` is `MEDIUMTEXT` on MySQL as
//! an item comment's is (see `m20261122_000019_long_text_on_mysql`).

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, char_len, integer, text};
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum DocumentComments {
    Table,
    Id,
    DocumentId,
    Number,
    VersionId,
    BlockKey,
    ReplyTo,
    Body,
    CreatedBy,
    CreatedAt,
    RunId,
}

#[derive(DeriveIden)]
enum ItemDocuments {
    Table,
    Id,
}

#[derive(DeriveIden)]
enum DocumentVersions {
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
const MYSQL_LONG_TEXT: &str = "ALTER TABLE document_comments MODIFY body MEDIUMTEXT NOT NULL";

fn restrict(
    name: &str,
    from: DocumentComments,
    to: (impl Iden + 'static, impl Iden + 'static),
) -> ForeignKeyCreateStatement {
    ForeignKey::create()
        .name(name)
        .from(DocumentComments::Table, from)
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
                    .table(DocumentComments::Table)
                    .col(char_len(DocumentComments::Id, ID_LEN).primary_key())
                    .col(char_len(DocumentComments::DocumentId, ID_LEN))
                    .col(integer(DocumentComments::Number))
                    .col(char_len(DocumentComments::VersionId, ID_LEN))
                    .col(ColumnDef::new(DocumentComments::BlockKey).string_len(32).null())
                    .col(ColumnDef::new(DocumentComments::ReplyTo).integer().null())
                    .col(text(DocumentComments::Body))
                    .col(char_len(DocumentComments::CreatedBy, ID_LEN))
                    .col(big_integer(DocumentComments::CreatedAt))
                    .col(ColumnDef::new(DocumentComments::RunId).char_len(ID_LEN).null())
                    .foreign_key(&mut restrict(
                        "fk_document_comments_document",
                        DocumentComments::DocumentId,
                        (ItemDocuments::Table, ItemDocuments::Id),
                    ))
                    .foreign_key(&mut restrict(
                        "fk_document_comments_version",
                        DocumentComments::VersionId,
                        (DocumentVersions::Table, DocumentVersions::Id),
                    ))
                    .foreign_key(&mut restrict(
                        "fk_document_comments_created_by",
                        DocumentComments::CreatedBy,
                        (Users::Table, Users::Id),
                    ))
                    .foreign_key(&mut restrict(
                        "fk_document_comments_run",
                        DocumentComments::RunId,
                        (ItemRuns::Table, ItemRuns::Id),
                    ))
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_document_comments_number")
                    .table(DocumentComments::Table)
                    .col(DocumentComments::DocumentId)
                    .col(DocumentComments::Number)
                    .unique()
                    .to_owned(),
            )
            .await?;
        if manager.get_database_backend() == DbBackend::MySql {
            manager.get_connection().execute_unprepared(MYSQL_LONG_TEXT).await?;
        }
        Ok(())
    }
}
