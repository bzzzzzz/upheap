//! Which Upheap comment is which Jira comment (`jira_comment_links`), so neither side's copy is sent back, and the
//! time the last poll of a link started (`jira_heap_links.polled_at`).
//!
//! The table is new. `polled_at` is nullable: a link never polled reads from the time it was made.

use sea_orm_migration::prelude::*;
use sea_orm_migration::schema::{big_integer, big_integer_null, char_len, string_len};

#[derive(DeriveMigrationName)]
pub struct Migration;

const ID_LEN: u32 = 36;
const JIRA_ID_LEN: u32 = 64;
const DIRECTION_LEN: u32 = 16;

#[derive(DeriveIden)]
enum JiraCommentLinks {
    Table,
    CommentId,
    JiraCommentId,
    Direction,
    CreatedAt,
}

#[derive(DeriveIden)]
enum JiraHeapLinks {
    Table,
    PolledAt,
}

#[derive(DeriveIden)]
enum ItemComments {
    Table,
    Id,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(JiraCommentLinks::Table)
                    .col(char_len(JiraCommentLinks::CommentId, ID_LEN).primary_key())
                    .col(string_len(JiraCommentLinks::JiraCommentId, JIRA_ID_LEN))
                    .col(string_len(JiraCommentLinks::Direction, DIRECTION_LEN))
                    .col(big_integer(JiraCommentLinks::CreatedAt))
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_jira_comment_links_comment")
                            .from(JiraCommentLinks::Table, JiraCommentLinks::CommentId)
                            .to(ItemComments::Table, ItemComments::Id)
                            .on_delete(ForeignKeyAction::Restrict)
                            .on_update(ForeignKeyAction::Restrict),
                    )
                    .to_owned(),
            )
            .await?;
        manager
            .create_index(
                Index::create()
                    .name("idx_jira_comment_links_jira_comment")
                    .table(JiraCommentLinks::Table)
                    .col(JiraCommentLinks::JiraCommentId)
                    .unique()
                    .to_owned(),
            )
            .await?;
        manager
            .alter_table(
                Table::alter()
                    .table(JiraHeapLinks::Table)
                    .add_column(big_integer_null(JiraHeapLinks::PolledAt))
                    .to_owned(),
            )
            .await
    }
}
