//! Changing teams: creating and renaming them, and adding, removing and promoting their members.
//!
//! Every team write locks the team row before it reads anything else, then reads the memberships and checks the
//! caller's permission on them, so two changes in one team run one after the other and the last-admin rule
//! ([`domain::team::ensure_admin_remains`]) sees both (see `lock_team_for`).

use domain::audit::{AuditAction, AuditField, EntityType};
use domain::handle::Handle;
use domain::heap::{Heap, HeapPolicy};
use domain::notification::NotificationKind;
use domain::permission::Permission;
use domain::team::{Membership, Role, Team, ensure_admin_remains};
use domain::text::Name;
use domain::user::User;
use domain::validation::Field;
use domain::{HeapId, NotificationId, TeamId, Timestamp, UserId, Version};
use serde_json::json;
use store::notifications::Notification;
use store::{ConnectionTrait, StoreError, TransactionTrait};

use super::{TeamDetail, load_team_detail};
use crate::error::handle_taken_on_duplicate;
use crate::handles::{free_team_slug, retry_derived_slug};
use crate::{Principal, ServiceError, Services};

/// Whether [`Services::add_member`] added someone or found them already in the team.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemberAdded {
    Added,
    AlreadyMember,
}

/// What [`Services::make_admin_by_operator`] did.
#[derive(Debug)]
pub struct OperatorAdmin {
    pub team: Team,
    pub user: User,
    /// Whether they were an admin already, so nothing changed.
    pub already_admin: bool,
}

/// Why [`Services::make_admin_by_operator`] found nobody to make an admin.
#[derive(Debug, thiserror::Error)]
pub enum MakeAdminError {
    #[error("no team has this slug")]
    NoSuchTeam,
    #[error("no user has this username")]
    NoSuchUser,
    #[error("the user is not a member of the team")]
    NotAMember,
    #[error(transparent)]
    Service(#[from] ServiceError),
}

impl From<StoreError> for MakeAdminError {
    fn from(error: StoreError) -> Self {
        Self::Service(error.into())
    }
}

/// A change to a team's name and slug. `None` leaves it as it is.
#[derive(Clone, Debug, Default)]
pub struct TeamPatch {
    pub name: Option<Name>,
    /// Refused on a personal team, whose slug is its owner's username.
    pub slug: Option<Handle>,
}

/// A team locked for a membership change, with its memberships read under the lock.
pub(super) struct LockedTeam {
    pub(super) team: Team,
    pub(super) members: Vec<Membership>,
}

impl LockedTeam {
    fn find(&self, user_id: UserId) -> Option<Membership> {
        self.members.iter().find(|m| m.user_id == user_id).copied()
    }
}

impl Services {
    /// Creates a team with the caller as its only admin, and its root heap, named and slugged after the team. Without
    /// a `slug`, one is made from the name. Fails with [`ServiceError::HandleTaken`] when the slug is taken, by a team or a username.
    pub async fn create_team(
        &self,
        principal: Principal,
        name: Name,
        slug: Option<Handle>,
    ) -> Result<TeamDetail, ServiceError> {
        let derived = slug.is_none();
        retry_derived_slug(derived, || self.try_create_team(principal, name.clone(), slug.clone())).await
    }

    async fn try_create_team(
        &self,
        principal: Principal,
        name: Name,
        slug: Option<Handle>,
    ) -> Result<TeamDetail, ServiceError> {
        let now = self.now();
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let slug = match slug {
            Some(slug) => slug,
            None => free_team_slug(&txn, &name).await?,
        };
        let team = Team {
            id: TeamId::from_uuid(self.new_id(now)),
            slug,
            name,
            personal_user: None,
            created_at: now,
            version: Version::INITIAL,
        };
        let membership = Membership {
            team_id: team.id,
            user_id: principal.user_id,
            role: Role::Admin,
            joined_at: now,
        };

        store::users::find_user(&txn, principal.user_id)
            .await?
            .ok_or(ServiceError::Unauthenticated)?;
        store::teams::insert_team(&txn, &team)
            .await
            .map_err(|e| handle_taken_on_duplicate(e, Field::Slug))?;
        store::teams::insert_membership(&txn, &membership).await?;
        let root = Heap {
            id: HeapId::from_uuid(self.new_id(now)),
            team_id: team.id,
            slug: team.slug.clone(),
            name: team.name.clone(),
            policy: HeapPolicy::default(),
            tag_order: Vec::new(),
            context: None,
            links: Vec::new(),
            agents_prepare: false,
            origin_id: None,
            archived_at: None,
            parent_id: None,
            archived_with_id: None,
            version: Version::INITIAL,
        };
        store::heaps::insert_heap(&txn, &root, now).await?;
        let entries = [
            self.team_audit_entry(
                principal,
                team.id,
                AuditAction::TeamCreated,
                EntityType::Team,
                *team.id.as_uuid(),
                json!({ AuditField::Slug.code(): team.slug.as_str(), AuditField::Name.code(): team.name.as_str() }),
                now,
            ),
            self.heap_audit_entry(
                principal,
                &root,
                AuditAction::HeapCreated,
                json!({ AuditField::Slug.code(): root.slug.as_str(), AuditField::Name.code(): root.name.as_str() }),
                now,
            ),
            self.team_audit_entry(
                principal,
                team.id,
                AuditAction::MemberAdded,
                EntityType::User,
                *principal.user_id.as_uuid(),
                json!({ AuditField::Role.code(): Role::Admin.code() }),
                now,
            ),
        ];
        for entry in &entries {
            store::audit::insert_audit_entry(&txn, entry).await?;
        }
        let detail = load_team_detail(
            &txn,
            &self.settings.group_teams,
            self.jira_site(),
            principal,
            team,
            self.now(),
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(team_id = %detail.team.id, user_id = %principal.user_id, "team created");
        Ok(detail)
    }

    /// Changes the team's name or slug if it is still at version `expected`. A patch that changes nothing succeeds
    /// without an audit entry, so sending a personal team's stored name back is allowed. A new name or slug fails
    /// with [`domain::team::TeamError::PersonalTeam`] on a personal team, and a slug that is taken with
    /// [`ServiceError::HandleTaken`]. The team's root heap takes the new name and slug in the same transaction.
    pub async fn update_team(
        &self,
        principal: Principal,
        team_id: TeamId,
        patch: TeamPatch,
        expected: Version,
    ) -> Result<TeamDetail, ServiceError> {
        // The root heap is locked before the team row, the order every write takes (architecture.md, Cycle detection
        // and locking): an item write in the root holds its row and then needs the team row's key. It is found before
        // the transaction, so no plain read inside it fixes the snapshot on MySQL; the root of a team never changes.
        let root_id = store::heaps::find_root_heap(&self.db, team_id)
            .await?
            .map(|root| root.id);
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let root = match root_id {
            Some(root_id) => store::heaps::lock_heap(&txn, root_id).await?,
            None => None,
        };
        let locked = lock_team_for(&txn, principal, team_id, Permission::ManageTeam).await?;
        let current = locked.team;
        if current.version != expected {
            return Err(ServiceError::VersionConflict {
                expected,
                current: current.version,
            });
        }
        let name = patch.name.filter(|name| *name != current.name);
        let slug = patch.slug.filter(|slug| *slug != current.slug);
        if name.is_none() && slug.is_none() {
            return load_team_detail(
                &txn,
                &self.settings.group_teams,
                self.jira_site(),
                principal,
                current,
                self.now(),
            )
            .await;
        }
        current.ensure_shared()?;
        if slug.is_some() {
            self.ensure_not_group_managed(team_id)?;
        }

        let mut diff = serde_json::Map::new();
        if let Some(name) = &name {
            diff.insert(
                AuditField::Name.code().into(),
                json!({ "before": current.name.as_str(), "after": name.as_str() }),
            );
        }
        if let Some(slug) = &slug {
            diff.insert(
                AuditField::Slug.code().into(),
                json!({ "before": current.slug.as_str(), "after": slug.as_str() }),
            );
        }
        let renamed = Team {
            name: name.unwrap_or_else(|| current.name.clone()),
            slug: slug.unwrap_or_else(|| current.slug.clone()),
            ..current.clone()
        };
        let saved = store::teams::update_team(&txn, &renamed, expected)
            .await
            .map_err(|e| handle_taken_on_duplicate(e, Field::Slug))?
            .ok_or(ServiceError::VersionConflict {
                expected,
                current: expected.next(),
            })?;
        let now = self.now();
        let root = root.ok_or(ServiceError::NotFound)?;
        self.follow_team_in_root(&txn, principal, root, &current, &saved, now)
            .await?;
        let entry = self.team_audit_entry(
            principal,
            team_id,
            AuditAction::TeamUpdated,
            EntityType::Team,
            *team_id.as_uuid(),
            serde_json::Value::Object(diff),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        // The issues of the items in its linked heaps link to them by the team's slug.
        if saved.slug != current.slug {
            let heaps: Vec<HeapId> = store::heaps::list_heaps_for_teams(&txn, &[team_id])
                .await?
                .into_iter()
                .map(|heap| heap.id)
                .collect();
            store::jira_outbox::mark_heap_items(&txn, &heaps, now).await?;
        }
        let detail = load_team_detail(
            &txn,
            &self.settings.group_teams,
            self.jira_site(),
            principal,
            saved,
            self.now(),
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(%team_id, user_id = %principal.user_id, "team updated");
        Ok(detail)
    }

    /// Carries the team's new name and slug to its root heap, which the caller has locked. A slug another heap of the
    /// team holds gives the root the first free `-2`, `-3`, ... instead.
    async fn follow_team_in_root(
        &self,
        txn: &store::DatabaseTransaction,
        principal: Principal,
        root: Heap,
        before: &Team,
        after: &Team,
        now: Timestamp,
    ) -> Result<(), ServiceError> {
        let mut renamed = root.clone();
        let mut diff = serde_json::Map::new();
        if after.name != before.name {
            renamed.name = after.name.clone();
            diff.insert(
                AuditField::Name.code().into(),
                json!({ "before": root.name.as_str(), "after": renamed.name.as_str() }),
            );
        }
        if after.slug != before.slug {
            let mut slug = after.slug.clone();
            let mut n = 1;
            while store::heaps::find_heap_by_slug(txn, after.id, &slug)
                .await?
                .is_some_and(|holder| holder.id != root.id)
            {
                n += 1;
                slug = after.slug.with_suffix(n);
            }
            if slug != root.slug {
                diff.insert(
                    AuditField::Slug.code().into(),
                    json!({ "before": root.slug.as_str(), "after": slug.as_str() }),
                );
                renamed.slug = slug;
            }
        }
        if diff.is_empty() {
            return Ok(());
        }
        self.write_heap(
            txn,
            principal,
            &renamed,
            root.version,
            AuditAction::HeapUpdated,
            serde_json::Value::Object(diff),
            now,
        )
        .await?;
        Ok(())
    }

    /// Adds an existing user to the team as a member. Adding someone who is already a member changes nothing and
    /// succeeds. Fails with [`ServiceError::UserNotFound`] when there is no such user, with
    /// [`ServiceError::UserNotAddable`] when the user blocked the team from adding them,
    /// [`ServiceError::UserUnconfirmed`] when the user hasn't confirmed their address, and with
    /// [`domain::team::TeamError::PersonalTeam`] on a personal team and [`domain::team::TeamError::GroupManaged`] on
    /// a group-managed one.
    pub async fn add_member(
        &self,
        principal: Principal,
        team_id: TeamId,
        user_id: UserId,
    ) -> Result<(TeamDetail, MemberAdded), ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let locked = lock_team_for(&txn, principal, team_id, Permission::ManageTeam).await?;
        locked.team.ensure_shared()?;
        self.ensure_not_group_managed(team_id)?;
        if locked.find(user_id).is_some() {
            let detail = load_team_detail(
                &txn,
                &self.settings.group_teams,
                self.jira_site(),
                principal,
                locked.team,
                self.now(),
            )
            .await?;
            return Ok((detail, MemberAdded::AlreadyMember));
        }
        store::users::find_user(&txn, user_id)
            .await?
            .ok_or(ServiceError::UserNotFound { user_id })?;
        if store::team_add_blocks::is_blocked(&txn, team_id, user_id).await? {
            return Err(ServiceError::UserNotAddable { user_id });
        }
        if !store::users::is_email_confirmed(&txn, user_id).await? {
            return Err(ServiceError::UserUnconfirmed { user_id });
        }

        let now = self.now();
        let membership = Membership {
            team_id,
            user_id,
            role: Role::Member,
            joined_at: now,
        };
        store::teams::insert_membership(&txn, &membership).await?;
        let entry = self.team_audit_entry(
            principal,
            team_id,
            AuditAction::MemberAdded,
            EntityType::User,
            *user_id.as_uuid(),
            json!({ AuditField::Role.code(): Role::Member.code() }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let notification = Notification {
            id: NotificationId::from_uuid(self.new_id(now)),
            kind: NotificationKind::TeamAdded,
            team_id: Some(team_id),
            actor_id: Some(principal.user_id),
            created_at: now,
            acknowledged_at: None,
        };
        store::notifications::insert_notification(&txn, user_id, &notification).await?;
        let detail = load_team_detail(
            &txn,
            &self.settings.group_teams,
            self.jira_site(),
            principal,
            locked.team,
            self.now(),
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(%team_id, member_id = %user_id, user_id = %principal.user_id, "member added");
        Ok((detail, MemberAdded::Added))
    }

    /// Makes a member an admin or an admin a member. Setting the role they already have succeeds without an audit
    /// entry. Fails with [`domain::team::TeamError::LastAdmin`] when it would leave the team without an admin, and
    /// with [`ServiceError::NotFound`] when `user_id` isn't a member.
    pub async fn change_member_role(
        &self,
        principal: Principal,
        team_id: TeamId,
        user_id: UserId,
        role: Role,
    ) -> Result<TeamDetail, ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let locked = lock_team_for(&txn, principal, team_id, Permission::ManageTeam).await?;
        let target = locked.find(user_id).ok_or(ServiceError::NotFound)?;
        if target.role == role {
            return load_team_detail(
                &txn,
                &self.settings.group_teams,
                self.jira_site(),
                principal,
                locked.team,
                self.now(),
            )
            .await;
        }
        ensure_admin_remains(team_id, &locked.members, user_id, Some(role))?;

        store::teams::update_role(&txn, team_id, user_id, role).await?;
        let now = self.now();
        let entry = self.team_audit_entry(
            principal,
            team_id,
            AuditAction::MemberRoleChanged,
            EntityType::User,
            *user_id.as_uuid(),
            json!({ AuditField::Role.code(): { "before": target.role.code(), "after": role.code() } }),
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        let detail = load_team_detail(
            &txn,
            &self.settings.group_teams,
            self.jira_site(),
            principal,
            locked.team,
            self.now(),
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(%team_id, member_id = %user_id, user_id = %principal.user_id, role = role.code(), "member role changed");
        Ok(detail)
    }

    /// Makes a member of the team with slug `slug` an admin, for the operator at the command line: a team can lose
    /// its last admin to a sync of provider groups, and nobody in it can make another. Someone who is an admin
    /// already succeeds without a change or an audit entry. Otherwise the change is recorded as made by the
    /// operator, with the person as its actor.
    pub async fn make_admin_by_operator(&self, slug: &str, username: &str) -> Result<OperatorAdmin, MakeAdminError> {
        let slug = Handle::parse(slug, Field::Slug).map_err(|_| MakeAdminError::NoSuchTeam)?;
        let username = Handle::parse(username, Field::Username).map_err(|_| MakeAdminError::NoSuchUser)?;
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let found = store::teams::find_team_by_slug(&txn, &slug)
            .await?
            .ok_or(MakeAdminError::NoSuchTeam)?;
        let user = store::users::find_user_by_username(&txn, &username)
            .await?
            .ok_or(MakeAdminError::NoSuchUser)?;
        let team = store::teams::lock_team(&txn, found.id)
            .await?
            .ok_or(MakeAdminError::NoSuchTeam)?;
        // Read after the lock: see `lock_team_for`.
        let member = store::teams::find_membership(&txn, team.id, user.id)
            .await?
            .ok_or(MakeAdminError::NotAMember)?;
        if member.role == Role::Admin {
            return Ok(OperatorAdmin {
                team,
                user,
                already_admin: true,
            });
        }

        if !store::teams::update_role(&txn, team.id, user.id, Role::Admin).await? {
            return Err(MakeAdminError::NotAMember);
        }
        let entry = self.team_audit_entry(
            Principal {
                user_id: user.id,
                run: None,
                review: None,
                source: None,
            },
            team.id,
            AuditAction::MemberRoleChanged,
            EntityType::User,
            *user.id.as_uuid(),
            json!({
                AuditField::Role.code(): { "before": member.role.code(), "after": Role::Admin.code() },
                AuditField::MadeBy.code(): "operator",
            }),
            self.now(),
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(team_id = %team.id, member_id = %user.id, "member made an admin by the operator");
        Ok(OperatorAdmin {
            team,
            user,
            already_admin: false,
        })
    }

    /// Takes `user_id` out of the team, and revokes every working invite link of the team, unless `user_id` is the
    /// caller, which is leaving. Removing someone who isn't a member succeeds. Fails with
    /// [`domain::team::TeamError::PersonalTeam`] on a personal team, whoever is named, and with
    /// [`domain::team::TeamError::LastAdmin`] for the last admin.
    pub async fn remove_member(
        &self,
        principal: Principal,
        team_id: TeamId,
        user_id: UserId,
    ) -> Result<(), ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let locked = lock_team_for(&txn, principal, team_id, Permission::ManageTeam).await?;
        locked.team.ensure_shared()?;
        let Some(target) = locked.find(user_id) else {
            return Ok(());
        };
        // Removing yourself is leaving, and the audit log says so.
        let action = if user_id == principal.user_id {
            AuditAction::MemberLeft
        } else {
            AuditAction::MemberRemoved
        };
        self.end_membership(txn, principal, &locked, target, action, false)
            .await
    }

    /// Takes the caller out of the team, and with `block_adds`, stops the team from adding them again until they lift
    /// the block or join through an invite link. Fails with [`domain::team::TeamError::LastAdmin`] for the last
    /// admin, and then blocks nothing.
    pub async fn leave_team(
        &self,
        principal: Principal,
        team_id: TeamId,
        block_adds: bool,
    ) -> Result<(), ServiceError> {
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let locked = lock_team_for(&txn, principal, team_id, Permission::LeaveTeam).await?;
        let target = locked.find(principal.user_id).ok_or(ServiceError::NotFound)?;
        self.end_membership(txn, principal, &locked, target, AuditAction::MemberLeft, block_adds)
            .await
    }

    async fn end_membership(
        &self,
        txn: store::DatabaseTransaction,
        principal: Principal,
        locked: &LockedTeam,
        target: Membership,
        action: AuditAction,
        block_adds: bool,
    ) -> Result<(), ServiceError> {
        let team_id = locked.team.id;
        locked.team.ensure_shared()?;
        ensure_admin_remains(team_id, &locked.members, target.user_id, None)?;
        let now = self.now();
        store::teams::delete_membership(&txn, team_id, target.user_id).await?;
        if block_adds {
            store::team_add_blocks::insert_block(&txn, team_id, target.user_id, now).await?;
        }
        self.release_lost_access(&txn, target.user_id, Some(team_id), principal, now)
            .await?;
        // Leaving by choice ends no link; a removal ends them all, so the person can't come back through one.
        let links_revoked = if action == AuditAction::MemberRemoved {
            self.revoke_working_links(&txn, principal, team_id, now).await?
        } else {
            0
        };
        let mut diff = json!({ AuditField::Role.code(): target.role.code() });
        if block_adds {
            diff[AuditField::BlockAdds.code()] = json!(true);
        }
        let entry = self.team_audit_entry(
            principal,
            team_id,
            action,
            EntityType::User,
            *target.user_id.as_uuid(),
            diff,
            now,
        );
        store::audit::insert_audit_entry(&txn, &entry).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(%team_id, member_id = %target.user_id, user_id = %principal.user_id, action = action.code(), links_revoked, "membership ended");
        Ok(())
    }
}

/// Locks the team row, reads the memberships, and checks the caller holds `permission` among them.
///
/// The lock comes before any other read on purpose. On MySQL the first plain read of a transaction fixes the snapshot
/// that later plain reads see, so a membership read made before the lock would hide changes that committed while
/// this one waited for it: two admins leaving at once would each still see the other, and both would go. Reading
/// after the lock sees every change that committed before it, including the caller's own demotion or removal.
///
/// Non-members get [`ServiceError::NotFound`], like a team that doesn't exist.
pub(super) async fn lock_team_for(
    db: &impl ConnectionTrait,
    principal: Principal,
    team_id: TeamId,
    permission: Permission,
) -> Result<LockedTeam, ServiceError> {
    let team = store::teams::lock_team(db, team_id)
        .await?
        .ok_or(ServiceError::NotFound)?;
    let members = store::teams::list_memberships(db, team_id).await?;
    let locked = LockedTeam { team, members };
    let caller = locked.find(principal.user_id).ok_or(ServiceError::NotFound)?;
    if !permission.is_granted_to(caller.role) {
        return Err(ServiceError::Forbidden(permission));
    }
    Ok(locked)
}
