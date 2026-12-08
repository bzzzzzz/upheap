//! An index on `audit_log (team_id, actor_user_id, created_at)`, so finding when each member of a team last acted in
//! it doesn't read the team's whole log.

use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[derive(DeriveIden)]
enum AuditLog {
    Table,
    TeamId,
    ActorUserId,
    CreatedAt,
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_index(
                Index::create()
                    .name("idx_audit_log_team_actor")
                    .table(AuditLog::Table)
                    .col(AuditLog::TeamId)
                    .col(AuditLog::ActorUserId)
                    .col(AuditLog::CreatedAt)
                    .to_owned(),
            )
            .await
    }
}
