//! A heap's link to a Jira epic (`jira_heap_links`), the Jira issue each item became (`jira_issue_links`) and the
//! items whose issues are to be brought up to date (`jira_outbox`).
//!
//! The tables are new, so no existing data is touched. They refer to `heaps`, `items` and `users` with restricting
//! foreign keys, as the other tables do.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{
    big_integer, big_integer_null, char_len, integer, string_len, string_len_null, text_null,
};

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;

#[derive(DeriveIden)]
enum JiraHeapLinks {
    Table,
    HeapId,
    LinkedBy,
    EpicKey,
    EpicId,
    ProjectId,
    IssueType,
    LastPassAt,
    LastError,
    UnlinkedAt,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum JiraIssueLinks {
    Table,
    ItemId,
    IssueId,
    IssueKey,
    DescriptionHash,
    CreatedAt,
    UpdatedAt,
}

#[derive(DeriveIden)]
enum JiraOutbox {
    Table,
    ItemId,
    ChangedAt,
    Attempts,
}

#[derive(DeriveIden)]
enum Heaps {
    Table,
    Id,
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

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(JiraHeapLinks::Table)
                    .col(char_len(JiraHeapLinks::HeapId, ID_LEN).primary_key())
                    .col(char_len(JiraHeapLinks::LinkedBy, ID_LEN))
                    .col(string_len(JiraHeapLinks::EpicKey, 64))
                    .col(string_len(JiraHeapLinks::EpicId, 64))
                    .col(string_len(JiraHeapLinks::ProjectId, 64))
                    .col(string_len(JiraHeapLinks::IssueType, 255))
                    .col(big_integer_null(JiraHeapLinks::LastPassAt))
                    .col(text_null(JiraHeapLinks::LastError))
                    .col(big_integer_null(JiraHeapLinks::UnlinkedAt))
                    .col(big_integer(JiraHeapLinks::CreatedAt))
                    .col(big_integer(JiraHeapLinks::UpdatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jira_heap_links_heap")
                            .from(JiraHeapLinks::Table, JiraHeapLinks::HeapId)
                            .to(Heaps::Table, Heaps::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jira_heap_links_user")
                            .from(JiraHeapLinks::Table, JiraHeapLinks::LinkedBy)
                            .to(Users::Table, Users::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(JiraIssueLinks::Table)
                    .col(char_len(JiraIssueLinks::ItemId, ID_LEN).primary_key())
                    .col(string_len(JiraIssueLinks::IssueId, 64))
                    .col(string_len(JiraIssueLinks::IssueKey, 64))
                    .col(string_len_null(JiraIssueLinks::DescriptionHash, 64))
                    .col(big_integer(JiraIssueLinks::CreatedAt))
                    .col(big_integer(JiraIssueLinks::UpdatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jira_issue_links_item")
                            .from(JiraIssueLinks::Table, JiraIssueLinks::ItemId)
                            .to(Items::Table, Items::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_table(
                Table::create()
                    .table(JiraOutbox::Table)
                    .col(char_len(JiraOutbox::ItemId, ID_LEN).primary_key())
                    .col(big_integer(JiraOutbox::ChangedAt))
                    .col(integer(JiraOutbox::Attempts))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jira_outbox_item")
                            .from(JiraOutbox::Table, JiraOutbox::ItemId)
                            .to(Items::Table, Items::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        // Serves the push's read of the oldest changes.
        manager
            .create_index(
                Index::create()
                    .name("idx_jira_outbox_changed_at")
                    .table(JiraOutbox::Table)
                    .col(JiraOutbox::ChangedAt)
                    .to_owned(),
            )
            .await
    }
}
