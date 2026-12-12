//! Teams as their members see them. Changing teams and their members is in `manage`.

mod blocks;
mod invite_links;
mod manage;

pub use blocks::TeamAddBlock;
use domain::audit::{AuditAction, EntityType};
use domain::heap::{Heap, HeapPriority};
use domain::permission::{
    HeapAction, MemberAction, Permission, TeamAction, allowed_heap_actions, allowed_member_actions,
    allowed_team_actions,
};
use domain::team::{Membership, Role, Team, TeamError};
use domain::user::User;
use domain::{HeapId, TeamId, Timestamp, UserId};
pub use invite_links::{InvitationView, InviteLinkView, InviteRegistered, InviteViewer};
pub use manage::{MakeAdminError, MemberAdded, OperatorAdmin, TeamPatch};
use store::audit::NewAuditEntry;
use store::{ConnectionTrait, StoreError};
use uuid::Uuid;

use crate::access::authorize_team;
use crate::group_teams::GroupTeams;
use crate::items::{ItemOrigin, count_open_items};
use crate::jira::{HeapJiraLink, load_heap_jira_link, load_heap_jira_links};
use crate::{Principal, ServiceError, Services};

/// A team as one of its members sees it.
#[derive(Debug)]
pub struct TeamDetail {
    pub team: Team,
    /// The caller's role in the team.
    pub role: Role,
    /// In the order they joined.
    pub members: Vec<MemberView>,
    /// By name, archived ones included.
    pub heaps: Vec<HeapView>,
    pub allowed_actions: Vec<TeamAction>,
    /// The provider groups whose members the team has, as configured, when the team is group-managed.
    pub managed_by_groups: Option<Vec<String>>,
}

/// One member of a team, with what the caller may do with them.
#[derive(Debug)]
pub struct MemberView {
    pub membership: Membership,
    /// The member's user, for their display name and, when [`email_shown`](Self::email_shown), their email.
    pub user: User,
    /// True until the member has acted in the team: made it, joined it through an invite link or their groups, or
    /// changed something in it since they were added.
    pub added: bool,
    /// Whether the caller may see the member's email: the member has acted in the team, or is the caller.
    pub email_shown: bool,
    /// Empty unless the caller is an admin.
    pub allowed_actions: Vec<MemberAction>,
}

/// A heap with what the caller may do with it.
#[derive(Debug)]
pub struct HeapView {
    pub heap: Heap,
    /// Items its list shows by default, before filters: open and in progress ones.
    pub open_count: u32,
    /// What the caller may do with the heap: every role that may view it can set their priority.
    pub allowed_actions: Vec<HeapAction>,
    /// The caller's own priority for the heap.
    pub priority: HeapPriority,
    /// The note the heap was made from. Read for one heap, `None` in lists, which don't look it up.
    pub origin: Option<ItemOrigin>,
    /// The Jira epic the heap is mirrored to; `None` without a link, and on a server with no Jira.
    pub jira_link: Option<HeapJiraLink>,
}

/// `heap` as a member with `role` sees it, with its open items counted at `now`.
pub(crate) async fn load_heap_view(
    db: &impl ConnectionTrait,
    jira_site: Option<&str>,
    heap: Heap,
    role: Role,
    user_id: UserId,
    now: Timestamp,
) -> Result<HeapView, ServiceError> {
    let open_count = count_heap_open_items(db, heap.id, now).await?;
    let priority = load_heap_priority(db, user_id, heap.id).await?;
    let jira_link = load_heap_jira_link(db, jira_site, heap.id).await?;
    with_origin(db, to_heap_view(heap, role, open_count, priority, jira_link)).await
}

/// `view` with the note its heap was made from. The note is in the heap's team, so whoever sees the heap sees it.
pub(crate) async fn with_origin(db: &impl ConnectionTrait, mut view: HeapView) -> Result<HeapView, ServiceError> {
    let Some(origin_id) = view.heap.origin_id else {
        return Ok(view);
    };
    let Some(item) = store::items::find_item(db, origin_id).await? else {
        return Ok(view);
    };
    let heap = store::heaps::find_heap(db, item.heap_id)
        .await?
        .ok_or(ServiceError::NotFound)?;
    let team = store::teams::find_team(db, heap.team_id)
        .await?
        .ok_or(ServiceError::NotFound)?;
    view.origin = Some(ItemOrigin { item, heap, team });
    Ok(view)
}

/// `user_id`'s priority for `heap_id`: the default until they set one.
pub(crate) async fn load_heap_priority(
    db: &impl ConnectionTrait,
    user_id: UserId,
    heap_id: HeapId,
) -> Result<HeapPriority, ServiceError> {
    Ok(store::heap_priorities::list_heap_priorities(db, user_id, &[heap_id])
        .await?
        .get(&heap_id)
        .copied()
        .unwrap_or(HeapPriority::DEFAULT))
}

/// How many open items `heap_id` has (see [`HeapView::open_count`]).
pub(crate) async fn count_heap_open_items(
    db: &impl ConnectionTrait,
    heap_id: HeapId,
    now: Timestamp,
) -> Result<u32, ServiceError> {
    Ok(count_open_items(db, &[heap_id], now)
        .await?
        .get(&heap_id)
        .copied()
        .unwrap_or(0))
}

/// `heap` as a member with `role` sees it, with `open_count` already counted, the member's `priority` loaded and its
/// `jira_link` read.
pub(crate) fn to_heap_view(
    heap: Heap,
    role: Role,
    open_count: u32,
    priority: HeapPriority,
    jira_link: Option<HeapJiraLink>,
) -> HeapView {
    HeapView {
        open_count,
        priority,
        jira_link,
        allowed_actions: allowed_heap_actions(&heap, role),
        heap,
        origin: None,
    }
}

/// `heaps`, in the same order, as the member `user_id` with `role` sees them, with their open items counted in one
/// query, their priorities in another and their Jira links in a third.
pub(crate) async fn load_heap_views(
    db: &impl ConnectionTrait,
    jira_site: Option<&str>,
    heaps: Vec<Heap>,
    role: Role,
    user_id: UserId,
    now: Timestamp,
) -> Result<Vec<HeapView>, ServiceError> {
    let ids: Vec<HeapId> = heaps.iter().map(|heap| heap.id).collect();
    let open_counts = count_open_items(db, &ids, now).await?;
    let priorities = store::heap_priorities::list_heap_priorities(db, user_id, &ids).await?;
    let mut jira_links = load_heap_jira_links(db, jira_site, &ids).await?;
    Ok(heaps
        .into_iter()
        .map(|heap| {
            let open_count = open_counts.get(&heap.id).copied().unwrap_or(0);
            let priority = priorities.get(&heap.id).copied().unwrap_or(HeapPriority::DEFAULT);
            let jira_link = jira_links.remove(&heap.id);
            to_heap_view(heap, role, open_count, priority, jira_link)
        })
        .collect())
}

impl Services {
    /// The team with its members and heaps. Non-members get [`ServiceError::NotFound`].
    pub async fn load_team(&self, principal: Principal, team_id: TeamId) -> Result<TeamDetail, ServiceError> {
        authorize_team(&self.db, principal, team_id, Permission::ViewTeam).await?;
        let team = store::teams::find_team(&self.db, team_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        load_team_detail(
            &self.db,
            &self.settings.group_teams,
            self.jira_site(),
            principal,
            team,
            self.now(),
        )
        .await
    }

    /// Refuses with [`TeamError::GroupManaged`] when the team's members come from provider groups.
    pub(crate) fn ensure_not_group_managed(&self, team_id: TeamId) -> Result<(), ServiceError> {
        match self.settings.group_teams.get(team_id) {
            Some(_) => Err(TeamError::GroupManaged { team_id }.into()),
            None => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)] // Every field of the entry differs between callers.
    pub(crate) fn team_audit_entry(
        &self,
        principal: Principal,
        team_id: TeamId,
        action: AuditAction,
        entity_type: EntityType,
        entity_id: Uuid,
        diff: serde_json::Value,
        now: Timestamp,
    ) -> NewAuditEntry {
        NewAuditEntry {
            id: self.new_id(now),
            team_id,
            heap_id: None,
            actor: principal.user_id,
            action,
            entity_type,
            entity_id,
            diff,
            run_id: None,
            source: principal.source,
            created_at: now,
        }
    }
}

/// The team as the caller sees it. Fails with [`ServiceError::NotFound`] if the caller isn't a member.
pub(super) async fn load_team_detail(
    db: &impl ConnectionTrait,
    group_teams: &GroupTeams,
    jira_site: Option<&str>,
    principal: Principal,
    team: Team,
    now: Timestamp,
) -> Result<TeamDetail, ServiceError> {
    let memberships = store::teams::list_memberships(db, team.id).await?;
    let caller = memberships
        .iter()
        .find(|m| m.user_id == principal.user_id)
        .copied()
        .ok_or(ServiceError::NotFound)?;
    let user_ids: Vec<UserId> = memberships.iter().map(|m| m.user_id).collect();
    let users = store::users::list_users(db, &user_ids).await?;
    // A member has acted when the team's log has an entry of theirs from their join on. Every join by choice writes one
    // (`team_created`, `member_joined`, `group_member_added`), but a direct add writes `member_added` with the admin as
    // actor, so it doesn't count: the added member's email stays hidden until they do something in the team. Entries
    // that only carry the member as actor (a rename recorded in every team, an operator's promotion) don't count
    // either; the store says which.
    let latest = store::audit::find_latest_entry_times_by_actor(db, team.id, &user_ids).await?;
    let members = memberships
        .iter()
        .map(|membership| {
            let user = users
                .iter()
                .find(|u| u.id == membership.user_id)
                .cloned()
                // The foreign key on team_members guarantees the user row.
                .ok_or(StoreError::CorruptRow {
                    table: "team_members",
                    id: membership.user_id.to_string(),
                    problem: "member has no user".to_owned(),
                })?;
            let added = latest
                .get(&membership.user_id)
                .is_none_or(|t| *t < membership.joined_at);
            Ok(MemberView {
                allowed_actions: allowed_member_actions(&memberships, &caller, membership),
                added,
                email_shown: !added || membership.user_id == principal.user_id,
                membership: *membership,
                user,
            })
        })
        .collect::<Result<Vec<_>, ServiceError>>()?;
    let heaps = store::heaps::list_heaps_for_teams(db, &[team.id]).await?;
    let heaps = load_heap_views(db, jira_site, heaps, caller.role, principal.user_id, now).await?;
    let managed_by_groups = group_teams.get(team.id).map(<[String]>::to_vec);
    Ok(TeamDetail {
        allowed_actions: allowed_team_actions(&team, &memberships, principal.user_id, managed_by_groups.is_some()),
        managed_by_groups,
        role: caller.role,
        team,
        members,
        heaps,
    })
}
