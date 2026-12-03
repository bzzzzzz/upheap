//! A person's agent heaps: the heaps their agent takes work from. Reading, adding to and taking from the set.

use domain::HeapId;
use domain::audit::{AuditAction, AuditField, EntityType};
use domain::heap::Heap;
use domain::permission::Permission;
use domain::team::Team;
use serde_json::json;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use crate::access::authorize_heap;
use crate::{Principal, ServiceError, Services};

/// A heap in the set, with its team.
#[derive(Debug)]
pub struct AgentHeap {
    pub heap: Heap,
    pub team: Team,
}

/// The set after a write, and whether the write changed it.
#[derive(Debug)]
pub struct AgentHeapChange {
    pub changed: bool,
    pub heaps: Vec<AgentHeap>,
}

impl Services {
    /// The heaps in the caller's set that are of teams they are a member of now, archived ones included, ordered by
    /// team slug then heap slug.
    pub async fn list_agent_heaps(&self, principal: Principal) -> Result<Vec<AgentHeap>, ServiceError> {
        self.load_agent_heaps(&self.db, principal).await
    }

    /// Adds the heap to the caller's set. Like the default heap, any role that may view the heap may do it, on an
    /// active or an archived heap, and non-members get [`ServiceError::NotFound`]. A heap already in the set succeeds
    /// and writes nothing.
    pub async fn add_agent_heap(&self, principal: Principal, heap_id: HeapId) -> Result<AgentHeapChange, ServiceError> {
        self.change_agent_heap(principal, heap_id, true).await
    }

    /// Takes the heap out of the caller's set. A heap that isn't in it succeeds and writes nothing. Access as for
    /// [`Services::add_agent_heap`].
    pub async fn remove_agent_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
    ) -> Result<AgentHeapChange, ServiceError> {
        self.change_agent_heap(principal, heap_id, false).await
    }

    /// Adds `heap_id` to the caller's set (`add`) or takes it out. A change is recorded in the caller's personal
    /// team, as for the default heap.
    async fn change_agent_heap(
        &self,
        principal: Principal,
        heap_id: HeapId,
        add: bool,
    ) -> Result<AgentHeapChange, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, as for the default heap: two requests of one person write one row and one entry.
        store::teams::lock_team(&txn, personal_team).await?;
        authorize_heap(&txn, principal, heap_id, Permission::ViewHeap).await?;
        let now = self.now();
        let changed = if add {
            store::agent_heaps::add_agent_heap(&txn, principal.user_id, heap_id, now).await?
        } else {
            store::agent_heaps::remove_agent_heap(&txn, principal.user_id, heap_id, now).await?
        };
        if changed {
            let (action, before, after) = if add {
                (AuditAction::AgentHeapAdded, None, Some(heap_id.to_string()))
            } else {
                (AuditAction::AgentHeapRemoved, Some(heap_id.to_string()), None)
            };
            let entry = self.team_audit_entry(
                principal,
                personal_team,
                action,
                EntityType::User,
                *principal.user_id.as_uuid(),
                json!({ AuditField::HeapId.code(): { "before": before, "after": after } }),
                now,
            );
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        let heaps = self.load_agent_heaps(&txn, principal).await?;
        txn.commit().await.map_err(StoreError::from)?;
        if changed {
            tracing::info!(user_id = %principal.user_id, %heap_id, added = add, "agent heaps changed");
        }
        Ok(AgentHeapChange { changed, heaps })
    }

    async fn load_agent_heaps(
        &self,
        db: &impl ConnectionTrait,
        principal: Principal,
    ) -> Result<Vec<AgentHeap>, ServiceError> {
        let ids = store::agent_heaps::list_agent_heaps(db, principal.user_id).await?;
        let teams: Vec<Team> = store::teams::list_teams_for_user(db, principal.user_id)
            .await?
            .into_iter()
            .map(|(team, _)| team)
            .collect();
        let mut heaps: Vec<AgentHeap> = store::heaps::find_heaps(db, &ids)
            .await?
            .into_iter()
            .filter_map(|heap| {
                let team = teams.iter().find(|team| team.id == heap.team_id)?.clone();
                Some(AgentHeap { heap, team })
            })
            .collect();
        heaps.sort_by(|a, b| {
            (a.team.slug.as_str(), a.heap.slug.as_str()).cmp(&(b.team.slug.as_str(), b.heap.slug.as_str()))
        });
        Ok(heaps)
    }
}
