//! The signed-in user and what they can reach.

use domain::audit::{AuditAction, AuditField, EntityType};
use domain::heap::{Heap, open_counts_with_below};
use domain::team::{Role, Team};
use domain::user::{DisplayName, ItemOpening, User};
use domain::{HeapId, TeamId, Version};
use serde_json::json;
use store::{StoreError, TransactionTrait};

use crate::items::count_open_items;
use crate::{Principal, ServiceError, Services};

/// The caller, their teams and each team's heaps.
#[derive(Debug)]
pub struct MeView {
    pub user: User,
    /// Whether the user has a local password: not a user who signs in through an OpenID Connect provider.
    pub has_password: bool,
    /// Whether the user may change their email address: they have a password to show, and the server has mail to
    /// send the link with.
    pub can_change_email: bool,
    /// Whether the user is an operator.
    pub operator: bool,
    /// The heap the user marked as their default, as stored: it may be archived or no longer theirs.
    pub default_heap: Option<HeapId>,
    /// How the user opens items from a list.
    pub item_opening: ItemOpening,
    pub teams: Vec<TeamView>,
}

#[derive(Debug)]
pub struct TeamView {
    pub team: Team,
    pub role: Role,
    /// Everyone in the team, the caller included.
    pub member_count: u32,
    /// Whether the team's members come from provider groups.
    pub group_managed: bool,
    /// By name, archived ones included.
    pub heaps: Vec<HeapOverview>,
}

/// A heap and how many items it has open.
#[derive(Debug)]
pub struct HeapOverview {
    pub heap: Heap,
    /// Items its list shows by default, before filters: open and in progress ones.
    pub open_count: u32,
    /// `open_count` plus that of every heap below this one at any depth, reached through heaps that aren't archived.
    pub total_open_count: u32,
}

impl Services {
    pub async fn load_me(&self, principal: Principal) -> Result<MeView, ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let has_password = store::users::find_password_hash(&self.db, principal.user_id)
            .await?
            .is_some();
        let teams = store::teams::list_teams_for_user(&self.db, principal.user_id).await?;
        let team_ids: Vec<_> = teams.iter().map(|(team, _)| team.id).collect();
        let member_counts = store::teams::count_members_by_team(&self.db, &team_ids).await?;
        let mut heaps = store::heaps::list_heaps_for_teams(&self.db, &team_ids).await?;
        let heap_ids: Vec<HeapId> = heaps.iter().map(|heap| heap.id).collect();
        let open_counts = count_open_items(&self.db, &heap_ids, self.now()).await?;

        let teams = teams
            .into_iter()
            .map(|(team, role)| {
                let (own, rest): (Vec<Heap>, Vec<Heap>) = heaps.drain(..).partition(|heap| heap.team_id == team.id);
                heaps = rest;
                let totals = open_counts_with_below(&own, &open_counts);
                let heaps = own
                    .into_iter()
                    .map(|heap| HeapOverview {
                        open_count: open_counts.get(&heap.id).copied().unwrap_or(0),
                        total_open_count: totals.get(&heap.id).copied().unwrap_or(0),
                        heap,
                    })
                    .collect();
                TeamView {
                    member_count: member_counts.get(&team.id).copied().unwrap_or(0),
                    group_managed: self.settings.group_teams.get(team.id).is_some(),
                    team,
                    role,
                    heaps,
                }
            })
            .collect();
        Ok(MeView {
            user,
            has_password,
            can_change_email: has_password && self.has_mail(),
            operator: store::users::is_operator(&self.db, principal.user_id).await?,
            default_heap: store::users::find_default_heap(&self.db, principal.user_id).await?,
            item_opening: store::users::find_item_opening(&self.db, principal.user_id).await?,
            teams,
        })
    }
}

impl Services {
    /// Changes the caller's display name if their user is still at version `expected`. The same name succeeds
    /// without an audit entry.
    ///
    /// The audit log is kept per team, so the change is recorded once in each team the user belongs to, where
    /// teammates see the name. A user in no team has nowhere to record it, and the change goes unrecorded.
    pub async fn update_display_name(
        &self,
        principal: Principal,
        display_name: DisplayName,
        expected: Version,
    ) -> Result<User, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let current = store::users::find_user(&txn, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        if current.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: current.version,
            });
        }
        if current.display_name == display_name {
            return Ok(current);
        }

        // Team rows first, then the user row: the order membership changes take them in (team, then the user rows their
        // inserts reference), so the two can't deadlock on MySQL. Group-managed teams come before the rest, each part in
        // ID order, as a SCIM write locks the mapped teams before the person's personal team.
        let mut team_ids: Vec<TeamId> = store::teams::list_teams_for_user(&txn, principal.user_id)
            .await?
            .into_iter()
            .map(|(team, _)| team.id)
            .collect();
        team_ids.sort_by_key(|team_id| (self.settings.group_teams.get(*team_id).is_none(), *team_id));
        for team_id in &team_ids {
            store::teams::lock_team(&txn, *team_id).await?;
        }

        let now = self.now();
        let diff = json!({
            AuditField::DisplayName.code(): { "before": current.display_name.as_str(), "after": display_name.as_str() }
        });
        for team_id in team_ids {
            let entry = self.team_audit_entry(
                principal,
                team_id,
                AuditAction::UserUpdated,
                EntityType::User,
                *principal.user_id.as_uuid(),
                diff.clone(),
                now,
            );
            store::audit::insert_audit_entry(&txn, &entry).await?;
        }
        let renamed = User {
            display_name,
            ..current.clone()
        };
        let saved =
            store::users::update_user(&txn, &renamed, expected)
                .await?
                .ok_or(ServiceError::VersionConflict {
                    expected,
                    current: expected.next(),
                })?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(user_id = %principal.user_id, "display name changed");
        Ok(saved)
    }
}

impl Services {
    /// Sets how the caller opens items from a list. Setting the way they already have succeeds and writes nothing. A
    /// change is recorded in the caller's personal team, as for the default heap.
    pub async fn set_item_opening(&self, principal: Principal, item_opening: ItemOpening) -> Result<(), ServiceError> {
        let user = store::users::find_user(&self.db, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        let personal_team = self.load_personal_team(&self.db, &user).await?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        // The personal team first, for the lock order and so each entry's "before" is the value it replaced.
        store::teams::lock_team(&txn, personal_team).await?;
        let before = store::users::find_item_opening(&txn, principal.user_id).await?;
        if before == item_opening {
            return Ok(());
        }
        store::users::set_item_opening(&txn, principal.user_id, item_opening).await?;
        let entry = self.team_audit_entry(
            principal,
            personal_team,
            AuditAction::ItemOpeningChanged,
            EntityType::User,
            *principal.user_id.as_uuid(),
            json!({
                AuditField::ItemOpening.code(): { "before": before.code(), "after": item_opening.code() },
            }),
            self.now(),
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(user_id = %principal.user_id, item_opening = item_opening.code(), "item opening changed");
        Ok(())
    }
}
