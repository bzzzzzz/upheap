//! The Jira account the server is set up with (`/jira`).

use domain::jira::JiraCheckStatus;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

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
