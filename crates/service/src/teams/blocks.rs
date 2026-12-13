//! A person's blocks on teams adding them: listing them and lifting one. Making one is part of leaving
//! (`Services::leave_team`).

use domain::TeamId;
use domain::audit::{AuditAction, EntityType};
use serde_json::json;
use store::{StoreError, TransactionTrait};

use crate::{Principal, ServiceError, Services};

pub use store::team_add_blocks::TeamAddBlock;

impl Services {
    /// The teams the caller blocked from adding them, newest first.
    pub async fn list_team_blocks(&self, principal: Principal) -> Result<Vec<TeamAddBlock>, ServiceError> {
        Ok(store::team_add_blocks::list_blocks(&self.db, principal.user_id).await?)
    }

    /// Lifts the caller's block on `team_id`, and records it in the team's log. Succeeds without a change when there
    /// was no block, whether the team exists or not. The caller needn't be a member, so the team isn't locked: a
    /// row's deletion is atomic, and an add that raced it either saw the block or didn't.
    pub async fn lift_team_block(&self, principal: Principal, team_id: TeamId) -> Result<(), ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        if !store::team_add_blocks::delete_block(&txn, team_id, principal.user_id).await? {
            return Ok(());
        }
        let entry = self.team_audit_entry(
            principal,
            team_id,
            AuditAction::TeamAddBlockLifted,
            EntityType::User,
            *principal.user_id.as_uuid(),
            json!({}),
            self.now(),
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(%team_id, user_id = %principal.user_id, "team add block lifted");
        Ok(())
    }
}
