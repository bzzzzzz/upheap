//! The Jira account the server is set up with (`/jira`), and a heap's link to a Jira epic.

use std::collections::BTreeMap;

use domain::jira::JiraCheckStatus;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::common::NeedDto;

/// The Jira site the server is set up with and how its account was last checked.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = Jira)]
pub struct JiraDto {
    /// The site's address, such as `https://example.atlassian.net/`.
    pub site: String,
    /// `null` until the first check.
    #[serde(default)]
    #[schema(required = true)]
    pub check: Option<JiraCheckDto>,
}

/// One check of the account.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = JiraCheck)]
pub struct JiraCheckDto {
    pub status: JiraCheckStatusDto,
    /// When it was made, in UTC milliseconds.
    pub at: i64,
    /// The account Jira named; `null` unless `status` is `ok`.
    #[serde(default)]
    #[schema(required = true)]
    pub account: Option<JiraAccountDto>,
    /// What went wrong; `null` when `status` is `ok`.
    #[serde(default)]
    #[schema(required = true)]
    pub message: Option<String>,
}

/// How a check went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = JiraCheckStatus)]
pub enum JiraCheckStatusDto {
    /// Jira accepted the token.
    Ok,
    /// Jira refused the token.
    Refused,
    /// The check couldn't finish: Jira was unreachable or answered something unusable.
    Failed,
    /// A status this client doesn't know: one the server added later. Only read, never sent, so it isn't in the API's
    /// schema.
    #[serde(other, skip_serializing)]
    Unknown,
}

impl From<JiraCheckStatus> for JiraCheckStatusDto {
    fn from(status: JiraCheckStatus) -> Self {
        match status {
            JiraCheckStatus::Ok => Self::Ok,
            JiraCheckStatus::Refused => Self::Refused,
            JiraCheckStatus::Failed => Self::Failed,
        }
    }
}

/// A Jira account.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = JiraAccount)]
pub struct JiraAccountDto {
    pub account_id: String,
    pub display_name: String,
}

/// A heap's link to a Jira epic: its items are mirrored to child issues of the epic.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = JiraLink)]
pub struct JiraLinkDto {
    /// The epic's key, such as `PROJ-12`.
    pub epic_key: String,
    /// The epic's page on the Jira site.
    pub url: String,
    /// When a push last finished with an item pushed and no error, in UTC milliseconds; `null` before the first.
    #[serde(default)]
    #[schema(required = true)]
    pub last_pass_at: Option<i64>,
    /// What the last push that touched the link got wrong, with the issue or item it was about; `null` when the
    /// last one went well.
    #[serde(default)]
    #[schema(required = true)]
    pub last_error: Option<String>,
}

/// Links a heap to a Jira epic, or moves its link to another epic.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = LinkJiraEpicRequest)]
pub struct LinkJiraEpicRequestDto {
    /// The epic's key, such as `PROJ-12`; trimmed and upper-cased.
    #[schema(example = "PROJ-12")]
    pub epic_key: String,
    /// The name of the issue type new child issues get; `Task` when left out. It isn't checked here: a wrong one shows
    /// as the first push's `last_error`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue_type: Option<String>,
    /// The Jira priority name to write for each need, replacing the default of that need (`idea` Lowest, `nice_to_have`
    /// Low, `expected` Medium, `critical` Highest); the needs left out keep theirs. Not checked here: a name the
    /// project lacks shows as Jira's refusal in `last_error`. Linking again without it goes back to the defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_map: Option<BTreeMap<NeedDto, String>>,
}

/// What a sync pushed.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(as = JiraSync)]
pub struct JiraSyncDto {
    /// Items brought up to date in Jira.
    pub pushed: u32,
    /// Items whose push failed; their links show why, and the next tick tries again.
    pub failed: u32,
    /// Items not reached in the time, or held back because the owner lost access to their heap: the next tick pushes
    /// them.
    pub left: u32,
}
