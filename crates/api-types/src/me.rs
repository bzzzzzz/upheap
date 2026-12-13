//! The signed-in user, their teams and heaps.

use domain::personal_token::TokenExpiry;
use domain::user::{ItemOpening, User};
use domain::validation::{Field, ValidationError};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::common::{HeapSummaryDto, RoleDto};

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = User)]
pub struct UserDto {
    pub id: Uuid,
    /// Also the slug of the user's personal team. Never changes.
    pub username: String,
    pub email: String,
    pub display_name: String,
    /// Send back in `If-Match` when changing the display name.
    pub version: u32,
}

impl From<&User> for UserDto {
    fn from(user: &User) -> Self {
        Self {
            id: *user.id.as_uuid(),
            username: user.username.to_string(),
            email: user.email.as_str().to_owned(),
            display_name: user.display_name.as_str().to_owned(),
            version: user.version.get(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamSummary)]
pub struct TeamDto {
    pub id: Uuid,
    /// The team's path is `/teams/{slug}`.
    pub slug: String,
    pub name: String,
    /// Whether this is the caller's personal team, which is theirs alone.
    pub personal: bool,
    /// The caller's role in this team.
    pub role: RoleDto,
    /// Everyone in the team, the caller included.
    pub member_count: u32,
    /// Whether the team's members come from its groups at the sign-in provider.
    // Defaults so this client reads a server older than group-managed teams, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub group_managed: bool,
    /// By name, archived ones included.
    pub heaps: Vec<HeapOverviewDto>,
}

/// A heap of one of the caller's teams, with how many items it has open.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = HeapOverview)]
pub struct HeapOverviewDto {
    #[serde(flatten)]
    pub heap: HeapSummaryDto,
    /// Items the heap's list shows by default, before filters: open and in progress ones, as the list's
    /// `unfiltered_count` with the default view.
    pub open_count: u32,
    /// `open_count` plus that of every heap below this one at any depth, reached through heaps that aren't archived.
    // Defaults so this client reads a server older than the total, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub total_open_count: u32,
    /// The heap of the same team this one sits under; `null` for the team's root heap, the only one with no parent.
    // Defaults so this client reads a server older than heap trees, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub parent_id: Option<Uuid>,
}

/// An action the caller can take on their account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = MeAction)]
pub enum MeActionDto {
    /// End the session or, behind a sign-on proxy, go to its sign-out.
    SignOut,
    /// Start a new team.
    CreateTeam,
    /// List and end the sign-ins of command-line and other clients (`/me/sign-ins`).
    ManageSignIns,
    /// Change the password (`POST /me/password`). Not for a user who signs in through a provider, who has none.
    ChangePassword,
    /// Change the email address (`POST /me/email-changes`). Only for a user with a password, on a server that has
    /// mail set up.
    ChangeEmail,
}

/// What the signed-in user gives to ask for a change of their email address.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = RequestEmailChange)]
pub struct RequestEmailChangeDto {
    /// The new address, which the link is mailed to. Trimmed and lowercased as at registration.
    pub email: String,
    /// The password now in use, to show it is the user and not someone at their open browser.
    pub current_password: String,
}

/// What the signed-in user gives to change their password.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = ChangePasswordRequest)]
pub struct ChangePasswordRequestDto {
    /// The password now in use, to show it is the user and not someone at their open browser.
    pub current_password: String,
    /// The new password, named as in registration so a length problem points at the same field. At least 10
    /// characters. May equal the current one.
    pub password: String,
}

/// What a password change did.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[schema(as = PasswordChanged)]
pub struct PasswordChangedDto {
    /// How many other sign-ins the change ended that were still live: other browsers, clients such as the
    /// command line, and personal tokens. The browser it was made from stays signed in on a new session, and isn't counted.
    pub ended_sign_ins: u32,
}

/// Which page of the account history to read.
#[derive(Clone, Debug, Default, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AccountHistoryQueryDto {
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
    /// Page size, 1 to 200. Defaults to 50.
    pub limit: Option<u64>,
}

/// What happened to the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = AccountEventKind)]
pub enum AccountEventKindDto {
    /// The user changed their password in Account.
    PasswordChanged,
    /// The operator made a reset link for the user.
    PasswordResetLinkMade,
    /// A password was set with a reset link.
    PasswordReset,
    /// The sign-in provider turned the account off, or removed its last record, or an operator turned it off.
    AccountDeactivated,
    /// The sign-in provider, or an operator, turned the account back on.
    AccountReactivated,
    /// An operator ended every sign-in of the account; it stays on.
    AccountSignInsEnded,
    /// The user changed their own priority for a heap.
    HeapPriorityChanged,
    /// The user asked to change their address, and a link was mailed to the new one.
    EmailChangeAsked,
    /// The address was changed with the link.
    EmailChanged,
    /// The address was confirmed, with the mailed link or by whoever runs the server.
    EmailConfirmed,
    /// The server's shell made the account an operator.
    OperatorGranted,
    /// The server's shell took the operator role from the account.
    OperatorRemoved,
    /// The user set, changed or cleared their default heap.
    DefaultHeapChanged,
    /// The user changed how items open from a list.
    ItemOpeningChanged,
    /// A kind this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// One event in the account's history.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AccountEvent)]
pub struct AccountEventDto {
    pub id: Uuid,
    pub kind: AccountEventKindDto,
    /// One sentence worded by the server: "Password changed. 2 other sign-ins ended."
    pub description: String,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When it happened, in the request's timezone, as the audit log words it: "9 Nov 2026, 14:05".
    pub created_label: String,
}

/// A page of the caller's account history, newest first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = AccountHistory)]
pub struct AccountHistoryDto {
    pub entries: Vec<AccountEventDto>,
    /// Pass as `cursor` for the next page; `null` on the last page.
    pub next_cursor: Option<String>,
}

/// One live sign-in of a client such as the CLI: the tokens it holds can still be used.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ClientSignIn)]
pub struct ClientSignInDto {
    /// Names the sign-in in `DELETE /me/sign-ins/{id}`.
    pub id: Uuid,
    /// The client: `upheap-cli`.
    pub client_id: String,
    /// What to call the client, such as "Upheap CLI".
    pub client_name: String,
    /// What to call this sign-in: the device name, else the client's `client_name`.
    pub label: String,
    /// What the client called the machine, such as its hostname. The client's claim and only a label. `null` for a
    /// sign-in that sent none.
    pub device_name: Option<String>,
    /// UTC milliseconds.
    pub signed_in_at: i64,
    /// The day it was signed in, in the request's timezone: "today", "yesterday", "3 Nov", or "3 Nov 2025".
    pub signed_in_label: String,
    /// UTC milliseconds: when the sign-in last got new tokens.
    pub last_used_at: i64,
    /// How long ago it last got new tokens, in calendar days in the request's timezone: "today", "2 days ago".
    pub last_used_label: String,
}

/// The caller's live sign-ins, the most recently used first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ClientSignInList)]
pub struct ClientSignInListDto {
    pub sign_ins: Vec<ClientSignInDto>,
}

/// One live personal token. The secret is never shown again after it is made.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = PersonalToken)]
pub struct PersonalTokenDto {
    /// Names the token in `DELETE /me/personal-tokens/{id}`.
    pub id: Uuid,
    /// What the person called it.
    pub name: String,
    /// UTC milliseconds.
    pub created_at: i64,
    /// The day it was made, in the request's timezone: "today", "yesterday", "3 Nov", or "3 Nov 2025".
    pub created_label: String,
    /// UTC milliseconds. `null` for a token that never expires.
    pub expires_at: Option<i64>,
    /// The day it stops working, worded like `created_label`. `null` for a token that never expires.
    pub expires_label: Option<String>,
    /// UTC milliseconds, precise to a minute. `null` until it is first used.
    pub last_used_at: Option<i64>,
    /// How long ago it was last used, in calendar days in the request's timezone: "today", "2 days ago". `null`
    /// until it is first used.
    pub last_used_label: Option<String>,
}

/// How long a new personal token lasts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = PersonalTokenExpiry)]
pub enum PersonalTokenExpiryDto {
    #[serde(rename = "30_days")]
    Days30,
    #[default]
    #[serde(rename = "90_days")]
    Days90,
    /// 365 days.
    #[serde(rename = "1_year")]
    Year1,
    #[serde(rename = "never")]
    Never,
}

impl From<PersonalTokenExpiryDto> for TokenExpiry {
    fn from(expiry: PersonalTokenExpiryDto) -> Self {
        match expiry {
            PersonalTokenExpiryDto::Days30 => Self::Days30,
            PersonalTokenExpiryDto::Days90 => Self::Days90,
            PersonalTokenExpiryDto::Year1 => Self::Year1,
            PersonalTokenExpiryDto::Never => Self::Never,
        }
    }
}

impl From<TokenExpiry> for PersonalTokenExpiryDto {
    fn from(expiry: TokenExpiry) -> Self {
        match expiry {
            TokenExpiry::Days30 => Self::Days30,
            TokenExpiry::Days90 => Self::Days90,
            TokenExpiry::Year1 => Self::Year1,
            TokenExpiry::Never => Self::Never,
        }
    }
}

/// What the signed-in user gives to make a personal token.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = PersonalTokenMake)]
#[serde(deny_unknown_fields)]
pub struct PersonalTokenMakeDto {
    /// What to call it, to tell it from the others: at most 64 characters, trimmed, without control characters.
    pub name: String,
    /// How long it lasts. Defaults to `90_days`.
    #[serde(default)]
    pub expires_in: PersonalTokenExpiryDto,
}

/// A personal token just made.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = PersonalTokenMade)]
pub struct PersonalTokenMadeDto {
    pub token: PersonalTokenDto,
    /// The secret, `uph_` and a random value, to give as `Authorization: Bearer`. Shown in this response only.
    pub secret: String,
}

/// The caller's live personal tokens, newest first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = PersonalTokenList)]
pub struct PersonalTokenListDto {
    pub tokens: Vec<PersonalTokenDto>,
    /// The expiries the caller may pick for a new token, shortest first. `never` is left out for an account that
    /// signs in through the provider, whose tokens must expire.
    pub expiries: Vec<PersonalTokenExpiryDto>,
}

/// A team the caller blocked from adding them.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamAddBlock)]
pub struct TeamAddBlockDto {
    pub team: TeamRefDto,
    /// UTC milliseconds.
    pub created_at: i64,
    /// When, as a date in the client's time zone (`Time-Zone` header).
    pub created_label: String,
}

/// A team by its handles.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamRef)]
pub struct TeamRefDto {
    pub id: Uuid,
    /// The team's slug now. Only to name the team: a former member can't open `/teams/{slug}`.
    pub slug: String,
    pub name: String,
}

/// The teams the caller blocked from adding them, newest first.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = TeamAddBlockList)]
pub struct TeamAddBlockListDto {
    pub blocks: Vec<TeamAddBlockDto>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Me)]
pub struct MeDto {
    pub user: UserDto,
    pub teams: Vec<TeamDto>,
    /// What the user may do with their account, such as signing out and making teams.
    #[serde(deserialize_with = "crate::common::known_values")]
    pub allowed_actions: Vec<MeActionDto>,
    /// Whether the user is an operator of the server, who reads every account and turns local ones off and on.
    // Defaults so this client reads a server older than operators, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub operator: bool,
    /// The heap the user marked as their default, as stored, or null: it may be archived, or of a team the user has
    /// left, so check it against `teams`. The web app opens on it.
    // Defaults so this client reads a server older than default heaps, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub default_heap: Option<Uuid>,
    /// How the user opens an item from a list on a tablet or a wide screen: beside the list, or full screen. Set with
    /// `PUT /me/item-opening`.
    // Defaults so this client reads a server older than this setting, which has none.
    #[serde(default)]
    #[schema(required = true)]
    pub item_opening: ItemOpeningDto,
}

/// How an item opens from a list on a tablet or a wide screen. A phone always shows it as a sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = ItemOpening)]
pub enum ItemOpeningDto {
    /// In the pane beside the list.
    #[default]
    Pane,
    /// Full screen.
    FullScreen,
    /// A way this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<ItemOpening> for ItemOpeningDto {
    fn from(item_opening: ItemOpening) -> Self {
        match item_opening {
            ItemOpening::Pane => Self::Pane,
            ItemOpening::FullScreen => Self::FullScreen,
        }
    }
}

impl TryFrom<ItemOpeningDto> for ItemOpening {
    type Error = ValidationError;

    /// Fails on a way this server doesn't know, which a request can carry.
    fn try_from(item_opening: ItemOpeningDto) -> Result<Self, Self::Error> {
        match item_opening {
            ItemOpeningDto::Pane => Ok(Self::Pane),
            ItemOpeningDto::FullScreen => Ok(Self::FullScreen),
            ItemOpeningDto::Unknown => Err(ValidationError::ValueUnknown {
                field: Field::ItemOpening,
            }),
        }
    }
}

/// What the signed-in user sets to change how items open.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = ItemOpeningRequest)]
#[serde(deny_unknown_fields)]
pub struct ItemOpeningPutDto {
    pub item_opening: ItemOpeningDto,
}

#[derive(Deserialize, ToSchema)]
#[schema(as = MePatchRequest)]
#[serde(deny_unknown_fields)]
pub struct MePatchDto {
    /// 1 to 100 characters.
    pub display_name: String,
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    fn a_team_from_a_server_before_group_managed_teams_is_not_group_managed() -> googletest::Result<()> {
        let body = r#"{"id": "00000000-0000-0000-0000-000000000001", "slug": "ops", "name": "Ops", "personal": false,
                       "role": "admin", "member_count": 3, "heaps": []}"#;

        let team: TeamDto = serde_json::from_str(body)?;

        verify_that!(team.group_managed, eq(false))
    }
}
