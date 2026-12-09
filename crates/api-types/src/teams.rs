//! Teams, their members and adding heaps to them.

use domain::permission::{MemberAction, TeamAction};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::common::RoleDto;
use crate::heaps::HeapDto;

/// An action the caller can take on a team.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = TeamAction)]
pub enum TeamActionDto {
    /// Not offered on a personal team, which is shown by its owner's name.
    Rename,
    /// Not offered on a personal team, whose slug is its owner's username.
    ChangeSlug,
    /// Not offered on a personal team.
    AddMember,
    /// Make, list and revoke the team's invite links. Not offered on a personal team.
    ManageInviteLinks,
    CreateHeap,
    Leave,
}

impl From<TeamAction> for TeamActionDto {
    fn from(action: TeamAction) -> Self {
        match action {
            TeamAction::Rename => Self::Rename,
            TeamAction::ChangeSlug => Self::ChangeSlug,
            TeamAction::AddMember => Self::AddMember,
            TeamAction::ManageInviteLinks => Self::ManageInviteLinks,
            TeamAction::CreateHeap => Self::CreateHeap,
            TeamAction::Leave => Self::Leave,
        }
    }
}

/// An action the caller can take on one member.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = MemberAction)]
pub enum MemberActionDto {
    Promote,
    Demote,
    Remove,
}

impl From<MemberAction> for MemberActionDto {
    fn from(action: MemberAction) -> Self {
        match action {
            MemberAction::Promote => Self::Promote,
            MemberAction::Demote => Self::Demote,
            MemberAction::Remove => Self::Remove,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamMember)]
pub struct MemberDto {
    pub user_id: Uuid,
    /// The member's path is `/teams/{team}/members/{username}`.
    pub username: String,
    pub display_name: String,
    /// `""` while the member is `added`, except in your own entry.
    pub email: String,
    /// True until the member has acted in the team: made it, joined it through an invite link or their groups, or
    /// changed something in it since they were added. Their `email` is `""` then, except in your own entry.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub added: bool,
    pub role: RoleDto,
    /// UTC milliseconds.
    pub joined_at: i64,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<MemberActionDto>,
}

/// A team with its members and heaps, as the caller sees it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Team)]
pub struct TeamDto {
    pub id: Uuid,
    /// Unique among teams and usernames; the team's path is `/teams/{slug}`.
    pub slug: String,
    pub name: String,
    /// Whether this is the caller's personal team: theirs alone, with their username as its slug.
    pub personal: bool,
    /// Send back in `If-Match` when renaming.
    pub version: u32,
    /// The caller's role.
    pub role: RoleDto,
    /// In the order they joined.
    pub members: Vec<MemberDto>,
    /// By name, archived ones included.
    pub heaps: Vec<HeapDto>,
    /// The provider groups whose members the team has, as the operator configured them; `null` for a team that
    /// isn't group-managed. Such a team takes no hand-added members, invite links or new slug.
    // Defaults so this client reads a server older than group-managed teams, which has none.
    #[serde(default)]
    pub managed_by_groups: Option<Vec<String>>,
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<TeamActionDto>,
}

/// A new team or heap.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = CreateNamedRequest)]
#[serde(deny_unknown_fields)]
pub struct CreateNamedDto {
    /// 1 to 100 characters.
    pub name: String,
    /// Lowercase letters, digits and single dashes, starting with a letter, 2 to 39 characters. Leave it out to have
    /// one made from the name: "My Team" gets `my-team`, or `my-team-2` if that is taken.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
}

/// A new heap, optionally made from a note.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = CreateHeapRequest)]
#[serde(deny_unknown_fields)]
pub struct CreateHeapDto {
    /// 1 to 100 characters.
    pub name: String,
    /// Lowercase letters, digits and single dashes, starting with a letter, 2 to 39 characters. Leave it out to have
    /// one made from the name: "My Heap" gets `my-heap`, or `my-heap-2` if that is taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// What the project is, in Markdown, as `PATCH …/heaps/{heap}` takes it; blank is none. Required in a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The open note of this team the heap is made from. The note stays as it is; it closes with `became`. Required
    /// in a run, where it must be the run's item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_id: Option<Uuid>,
    /// An active heap of this team to put the new heap under; left out, it goes under the team's root heap. In a run
    /// it must be the heap of the note the heap is made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Uuid>,
}

#[derive(Deserialize, ToSchema)]
#[schema(as = AddMemberRequest)]
#[serde(deny_unknown_fields)]
pub struct AddMemberDto {
    /// From `GET /users`. New members join as `member`.
    pub user_id: Uuid,
}

/// What to do besides leaving a team. The whole body is optional.
#[derive(Serialize, Deserialize, ToSchema)]
#[schema(as = LeaveTeamRequest)]
#[serde(deny_unknown_fields)]
pub struct LeaveTeamDto {
    /// Also stop the team from adding the caller again, until they lift the block (`DELETE /me/team-blocks/{team}`)
    /// or join through the team's invite link. Defaults to `false`.
    #[serde(default)]
    pub block_adds: bool,
}

/// A change to a team. Leave a field out to keep it.
#[derive(Deserialize, ToSchema)]
#[schema(as = TeamPatchRequest)]
#[serde(deny_unknown_fields)]
pub struct TeamPatchDto {
    /// 1 to 100 characters. A new name is refused with `personal_team` on a personal team.
    pub name: Option<String>,
    /// Lowercase letters, digits and single dashes, starting with a letter, 2 to 39 characters. Refused with
    /// `personal_team` on a personal team. Links with the old slug stop working.
    pub slug: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[schema(as = MemberPatchRequest)]
#[serde(deny_unknown_fields)]
pub struct MemberPatchDto {
    pub role: RoleDto,
}
