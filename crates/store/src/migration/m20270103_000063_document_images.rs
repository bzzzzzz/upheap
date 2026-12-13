//! Images of an item's documents, stored by content hash. An image belongs to the item, not to a version: any
//! document of the item may reference it as `image:<sha256>`. A row is never changed or deleted, so it has no
//! `version` column. The unique index on `(item_id, sha256)` makes uploading the same bytes twice a no-op.
//!
//! The bytes are `LONGBLOB` on MySQL, where sea-query's blob is a 64 KB `BLOB` (see `m20270101_000061_documents`
//! for the same step with `MEDIUMTEXT`); `bytea` on Postgres and `BLOB` on SQLite.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, char_len, string_len};
use sea_orm_migration::sea_orm::DbBackend;

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum DocumentImages {
    Table,
    Id,
    ItemId,
    Sha256,
    ContentType,
    Bytes,
    CreatedAt,
}

#[derive(DeriveIden)]
enum Items {
    Table,
    Id,
}

/// The column with its nullability, which `MODIFY` must state again.
const MYSQL_LONG_BLOB: &str = "ALTER TABLE document_images MODIFY bytes LONGBLOB NOT NULL";

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(DocumentImages::Table)
                    .col(char_len(DocumentImages::Id, ID_LEN).primary_key())
                    .col(char_len(DocumentImages::ItemId, ID_LEN))
                    .col(char_len(DocumentImages::Sha256, 64))
                    .col(string_len(DocumentImages::ContentType, 16))
                    .col(ColumnDef::new(DocumentImages::Bytes).blob().not_null())
                    .col(big_integer(DocumentImages::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_document_images_item")
                            .from(DocumentImages::Table, DocumentImages::ItemId)
                            .to(Items::Table, Items::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("uq_document_images_sha256")
                    .table(DocumentImages::Table)
                    .col(DocumentImages::ItemId)
                    .col(DocumentImages::Sha256)
                    .unique()
                    .to_owned(),
            )
            .await?;
        if manager.get_database_backend() == DbBackend::MySql {
            manager.get_connection().execute_unprepared(MYSQL_LONG_BLOB).await?;
        }
        Ok(())
    }
}
