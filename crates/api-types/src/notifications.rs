//! What the app tells the signed-in user (`/me/notifications`).

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::common::UserRefDto;
use crate::me::TeamRefDto;

/// The caller's notifications.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Notifications)]
pub struct NotificationsDto {
    /// How many of the caller's notifications are unacknowledged. At most 50 are in `rows`; this is the true count.
    pub unacknowledged: u32,
    /// The latest 50: unacknowledged ones first, then acknowledged ones, newest first in each group.
    pub rows: Vec<NotificationDto>,
}

/// What a notification tells. More kinds can join.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = NotificationKind)]
pub enum NotificationKindDto {
    /// An admin added the caller to a team.
    TeamAdded,
    /// A kind this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// One notification.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Notification)]
pub struct NotificationDto {
    pub id: Uuid,
    pub kind: NotificationKindDto,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When, as days ago in the client's time zone (`Time-Zone` header).
    pub created_label: String,
    /// UTC milliseconds; `null` while the caller hasn't acknowledged it.
    // Decoding tolerates an older server that doesn't send it; every response of this server does, so the schema
    // says required.
    #[serde(default)]
    #[schema(required = true)]
    pub acknowledged_at: Option<i64>,
    /// What a `team_added` tells; `null` on the other kinds.
    #[serde(default)]
    #[schema(required = true)]
    pub team_added: Option<TeamAddedDto>,
}

/// An admin adding the caller to a team.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamAdded)]
pub struct TeamAddedDto {
    /// The team as it is now.
    pub team: TeamRefDto,
    /// The admin who added the caller, as they are now.
    pub actor: UserRefDto,
    pub membership: TeamMembershipDto,
}

/// Whether the caller is still in the team, and if not, how they went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = TeamMembership)]
pub enum TeamMembershipDto {
    /// In the team now.
    Member,
    /// Left it by choice.
    Left,
    /// An admin or the identity provider's groups removed them.
    Removed,
}
