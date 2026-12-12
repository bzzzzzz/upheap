//! A small Jira Cloud REST client: basic auth with an account's email and API token, and the calls the server makes.
//! Depends on nothing in the workspace.
//!
//! Every call goes through one private helper that maps Jira's refusals to [`JiraError`] and waits out a short
//! rate limit. Nothing here logs: the caller decides what an error means, and the token is in no error. The structs
//! an answer is read into hold only the fields the server uses.

#![forbid(unsafe_code)]

mod adf;

pub use adf::{adf_to_markdown, markdown_to_adf};

use std::collections::BTreeMap;
use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

/// How long one request may take, connecting and reading the body.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest `Retry-After` the client waits out; a longer one is the caller's to handle.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);
/// How many times a rate-limited request is sent again.
const MAX_RETRIES: u32 = 2;

/// Why a call to Jira failed.
#[derive(Debug, thiserror::Error)]
pub enum JiraError {
    /// `401`: the credentials are wrong or revoked.
    #[error("Jira refused the account's credentials (status {status})")]
    Unauthorized { status: u16 },
    /// `403`: the account is known but isn't allowed to do this, which may be about one issue or project only.
    #[error("Jira says the account isn't allowed to do this (status {status})")]
    Forbidden { status: u16 },
    #[error("Jira is rate limiting the account{}", retry_hint(*.retry_after))]
    RateLimited { retry_after: Option<Duration> },
    #[error("Jira has no such resource, or the account can't see it (status 404)")]
    NotFound,
    #[error("Jira answered with status {status}{}", message_list(.messages))]
    Status {
        status: u16,
        messages: Vec<String>,
        /// The fields Jira's answer names as wrong, by field ID, with its message for each; part of `messages`.
        field_errors: BTreeMap<String, String>,
    },
    #[error("can't reach Jira")]
    Transport(#[source] reqwest::Error),
    #[error("Jira's answer can't be read")]
    Body(#[source] reqwest::Error),
}

impl JiraError {
    /// Whether the failure says nothing about what was asked and a later try may go well: rate limiting, a network
    /// failure or timeout, an answer that can't be read off the wire, `408` and any `5xx`.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::RateLimited { .. } | Self::Transport(_) => true,
            Self::Status { status, .. } => *status >= 500 || *status == 408,
            Self::Body(error) => !error.is_decode(),
            Self::Unauthorized { .. } | Self::Forbidden { .. } | Self::NotFound => false,
        }
    }
}

impl JiraError {
    /// Whether Jira answered with a `5xx`: a failure on its side, which a write may or may not have been done
    /// before.
    pub fn is_server_error(&self) -> bool {
        matches!(self, Self::Status { status, .. } if *status >= 500)
    }

    /// The fields a `400` names as wrong, by field ID, with Jira's message for each; empty for any other failure.
    pub fn field_errors(&self) -> &BTreeMap<String, String> {
        static NONE: BTreeMap<String, String> = BTreeMap::new();
        match self {
            Self::Status {
                status: 400,
                field_errors,
                ..
            } => field_errors,
            _ => &NONE,
        }
    }
}

fn retry_hint(retry_after: Option<Duration>) -> String {
    retry_after.map_or_else(String::new, |wait| format!(", asking to wait {} s", wait.as_secs()))
}

fn message_list(messages: &[String]) -> String {
    if messages.is_empty() {
        String::new()
    } else {
        format!(": {}", messages.join("; "))
    }
}

/// Why the HTTP client can't be built.
#[derive(Debug, thiserror::Error)]
#[error("can't build the HTTP client for Jira")]
pub struct ClientError(#[source] reqwest::Error);

/// The account the credentials belong to.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Myself {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
}

/// Jira's error body: `errorMessages` and a map from field to message.
#[derive(Default, Deserialize)]
struct ErrorBody {
    #[serde(default, rename = "errorMessages")]
    error_messages: Vec<String>,
    #[serde(default)]
    errors: BTreeMap<String, String>,
}

/// A Jira Cloud site and the account that calls it. Has no `Debug`: it holds the API token.
pub struct Client {
    http: reqwest::Client,
    site: url::Url,
    email: String,
    api_token: String,
}

impl Client {
    /// A client for `site` that signs in as `email` with `api_token`. No redirects, so the token never goes to
    /// another address, and a 10 s timeout. Makes no request.
    pub fn new(site: url::Url, email: String, api_token: String) -> Result<Self, ClientError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(ClientError)?;
        Ok(Self {
            http,
            site,
            email,
            api_token,
        })
    }

    /// The account the credentials belong to: `GET /rest/api/3/myself`.
    pub async fn load_myself(&self) -> Result<Myself, JiraError> {
        let response = self.send(Method::GET, &["myself"], &[], None).await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// `GET /rest/api/3/issue/{key_or_id}?fields={fields}`: the issue with the listed fields (a comma-separated list).
    /// [`JiraError::NotFound`] when there is no such issue or the account can't see it.
    pub async fn load_issue(&self, key_or_id: &str, fields: &str) -> Result<Issue, JiraError> {
        let response = self
            .send(Method::GET, &["issue", key_or_id], &[("fields", fields)], None)
            .await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// `POST /rest/api/3/issue`: makes an issue under `issue.parent_id`. A create whose answer is lost (a timeout, a
    /// dropped connection) may have been made, and trying again makes a duplicate: inherent to `POST`.
    pub async fn create_issue(&self, issue: &NewIssue<'_>) -> Result<CreatedIssue, JiraError> {
        let mut fields = json!({
            "project": { "id": issue.project_id },
            "issuetype": { "name": issue.issue_type },
            "parent": { "id": issue.parent_id },
            "summary": issue.summary,
        });
        if let Some(description) = &issue.description {
            fields["description"] = description.clone();
        }
        if let Some(priority) = issue.priority {
            fields["priority"] = json!({ "name": priority });
        }
        if let Some(due_date) = &issue.due_date {
            fields["duedate"] = json!(due_date);
        }
        if let Some(labels) = &issue.labels {
            fields["labels"] = json!(labels);
        }
        let body = json!({ "fields": fields });
        let response = self.send(Method::POST, &["issue"], &[], Some(&body)).await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// `PUT /rest/api/3/issue/{id}`: changes the fields `edit` sets and leaves the others. When `edit` sets the
    /// description, asks Jira to return the edited issue (`returnIssue=true`) and returns it, so the description is
    /// seen as Jira stored it; otherwise returns `None`.
    pub async fn edit_issue(&self, id: &str, edit: &IssueEdit<'_>) -> Result<Option<Issue>, JiraError> {
        let mut fields = serde_json::Map::new();
        if let Some(summary) = edit.summary {
            fields.insert("summary".to_owned(), json!(summary));
        }
        if let Some(description) = &edit.description {
            fields.insert("description".to_owned(), description.clone());
        }
        if let Some(parent_id) = edit.parent_id {
            fields.insert("parent".to_owned(), json!({ "id": parent_id }));
        }
        if let Some(priority) = edit.priority {
            fields.insert("priority".to_owned(), json!({ "name": priority }));
        }
        if let Some(due_date) = &edit.due_date {
            fields.insert("duedate".to_owned(), json!(due_date));
        }
        if let Some(labels) = &edit.labels {
            fields.insert("labels".to_owned(), json!(labels));
        }
        let body = json!({ "fields": fields });
        if edit.description.is_none() {
            self.send(Method::PUT, &["issue", id], &[], Some(&body)).await?;
            return Ok(None);
        }
        let response = self
            .send(Method::PUT, &["issue", id], &[("returnIssue", "true")], Some(&body))
            .await?;
        response.json().await.map(Some).map_err(JiraError::Body)
    }

    /// `GET /rest/api/3/issue/{id}/transitions?expand=transitions.fields`: the moves open to the issue now, with the
    /// fields each one's screen asks for.
    pub async fn list_transitions(&self, id: &str) -> Result<Vec<Transition>, JiraError> {
        let response = self
            .send(
                Method::GET,
                &["issue", id, "transitions"],
                &[("expand", "transitions.fields")],
                None,
            )
            .await?;
        let list: TransitionList = response.json().await.map_err(JiraError::Body)?;
        Ok(list.transitions)
    }

    /// `POST /rest/api/3/issue/{id}/transitions`: moves the issue by `transition_id`, setting its resolution to
    /// `resolution_id` when given.
    pub async fn transition_issue(
        &self,
        id: &str,
        transition_id: &str,
        resolution_id: Option<&str>,
    ) -> Result<(), JiraError> {
        let mut body = json!({ "transition": { "id": transition_id } });
        if let Some(resolution_id) = resolution_id {
            body["fields"] = json!({ "resolution": { "id": resolution_id } });
        }
        self.send(Method::POST, &["issue", id, "transitions"], &[], Some(&body))
            .await?;
        Ok(())
    }

    /// `GET /rest/api/3/issue/{id}/comment?orderBy=created&maxResults=5000`: the issue's comments, oldest first. One
    /// page: an Upheap item takes at most 200 comments, so a longer thread can't be copied whole anyway.
    pub async fn list_comments(&self, id: &str) -> Result<Vec<JiraComment>, JiraError> {
        let response = self
            .send(
                Method::GET,
                &["issue", id, "comment"],
                &[("orderBy", "created"), ("maxResults", "5000")],
                None,
            )
            .await?;
        let list: CommentList = response.json().await.map_err(JiraError::Body)?;
        Ok(list.comments)
    }

    /// `POST /rest/api/3/issue/{id}/comment`: adds a comment whose body is the ADF document `body`. An add whose
    /// answer is lost (a timeout, a dropped connection) may have been made, and trying again makes a duplicate:
    /// inherent to `POST`.
    pub async fn add_comment(&self, id: &str, body: Value) -> Result<CreatedComment, JiraError> {
        let body = json!({ "body": body });
        let response = self
            .send(Method::POST, &["issue", id, "comment"], &[], Some(&body))
            .await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// `POST /rest/api/3/search/jql`: one page of the issues `jql` finds, by ID and update time. Pass the previous page's
    /// `next_page_token` for the next one.
    pub async fn search_issues(&self, jql: &str, next_page_token: Option<&str>) -> Result<SearchPage, JiraError> {
        let mut body = json!({ "jql": jql, "fields": ["updated", "description"], "maxResults": 5000 });
        if let Some(token) = next_page_token {
            body["nextPageToken"] = json!(token);
        }
        let response = self.send(Method::POST, &["search", "jql"], &[], Some(&body)).await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// Sends the request to `/rest/api/3/{segments}` (each segment encoded) with `query` and the JSON `body`, and
    /// returns the answer when it is a success. Waits out a `429` whose `Retry-After` is short, at most twice.
    async fn send(
        &self,
        method: Method,
        segments: &[&str],
        query: &[(&str, &str)],
        body: Option<&Value>,
    ) -> Result<reqwest::Response, JiraError> {
        let mut url = self.site.clone();
        // The site is an http(s) address, which can be a base.
        if let Ok(mut path) = url.path_segments_mut() {
            path.pop_if_empty().extend(["rest", "api", "3"]).extend(segments);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut retries = 0;
        loop {
            let mut request = self
                .http
                .request(method.clone(), url.clone())
                .basic_auth(&self.email, Some(&self.api_token))
                .header(reqwest::header::ACCEPT, "application/json");
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await.map_err(JiraError::Transport)?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            match status.as_u16() {
                code @ 401 => return Err(JiraError::Unauthorized { status: code }),
                code @ 403 => return Err(JiraError::Forbidden { status: code }),
                404 => return Err(JiraError::NotFound),
                429 => {
                    let retry_after = response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    match retry_after {
                        Some(wait) if wait <= MAX_RETRY_WAIT && retries < MAX_RETRIES => {
                            retries += 1;
                            tokio::time::sleep(wait).await;
                        }
                        _ => return Err(JiraError::RateLimited { retry_after }),
                    }
                }
                code => {
                    let body: ErrorBody = response.json().await.unwrap_or_default();
                    let messages = body
                        .error_messages
                        .into_iter()
                        .chain(body.errors.iter().map(|(field, message)| format!("{field}: {message}")))
                        .collect();
                    return Err(JiraError::Status {
                        status: code,
                        messages,
                        field_errors: body.errors,
                    });
                }
            }
        }
    }
}

/// An issue, with the fields asked for in [`Client::load_issue`]; the others are absent.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Issue {
    pub id: String,
    pub key: String,
    pub fields: IssueFields,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct IssueFields {
    pub summary: Option<String>,
    pub status: Option<Status>,
    pub parent: Option<IssueRef>,
    #[serde(rename = "issuetype")]
    pub issue_type: Option<IssueType>,
    pub project: Option<IssueRef>,
    pub priority: Option<NamedRef>,
    /// `YYYY-MM-DD`.
    pub duedate: Option<String>,
    pub labels: Option<Vec<String>>,
    /// An ADF document; `None` when it is empty or wasn't asked for.
    pub description: Option<Value>,
}

/// Something Jira knows by name, such as a priority.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct NamedRef {
    pub name: String,
}

/// Another issue or a project, by ID.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct IssueRef {
    pub id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct IssueType {
    pub name: String,
    /// 1 for an epic, 0 for the issues in one, -1 for their subtasks.
    #[serde(rename = "hierarchyLevel")]
    pub hierarchy_level: i32,
}

/// Where an issue stands in its workflow.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Status {
    pub name: String,
    #[serde(rename = "statusCategory")]
    pub category: StatusCategory,
}

/// A status's category, which every workflow has: `new` (To Do), `indeterminate` (In Progress) or `done`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct StatusCategory {
    pub key: String,
}

/// An issue to make.
#[derive(Clone, Debug)]
pub struct NewIssue<'a> {
    pub project_id: &'a str,
    /// The issue type's name.
    pub issue_type: &'a str,
    /// The epic's ID.
    pub parent_id: &'a str,
    pub summary: &'a str,
    /// An ADF document, or none.
    pub description: Option<Value>,
    /// The priority's name.
    pub priority: Option<&'a str>,
    /// `YYYY-MM-DD`.
    pub due_date: Option<String>,
    pub labels: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct CreatedIssue {
    pub id: String,
    pub key: String,
}

/// The fields of an issue to change; `None` leaves a field as it is.
#[derive(Clone, Debug, Default)]
pub struct IssueEdit<'a> {
    pub summary: Option<&'a str>,
    /// An ADF document, or `Value::Null` to clear it.
    pub description: Option<Value>,
    pub parent_id: Option<&'a str>,
    /// The priority's name.
    pub priority: Option<&'a str>,
    /// `YYYY-MM-DD`, or `Some(None)` to clear the due date.
    pub due_date: Option<Option<String>>,
    /// The whole set of labels, replacing the issue's.
    pub labels: Option<Vec<String>>,
}

impl IssueEdit<'_> {
    pub fn is_empty(&self) -> bool {
        self.summary.is_none()
            && self.description.is_none()
            && self.parent_id.is_none()
            && self.priority.is_none()
            && self.due_date.is_none()
            && self.labels.is_none()
    }
}

#[derive(Deserialize)]
struct TransitionList {
    transitions: Vec<Transition>,
}

/// A move an issue can make now.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub to: Status,
    /// The fields its screen asks for, by field ID.
    #[serde(default)]
    pub fields: BTreeMap<String, TransitionField>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct TransitionField {
    #[serde(default, rename = "allowedValues")]
    pub allowed_values: Vec<AllowedValue>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct AllowedValue {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct CommentList {
    comments: Vec<JiraComment>,
}

/// A comment on an issue.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct JiraComment {
    pub id: String,
    /// `None` for a comment whose author was deleted.
    pub author: Option<Author>,
    /// An ADF document.
    pub body: Option<Value>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Author {
    /// Missing for some accounts (an app, a user whose name is hidden): "Unknown" then.
    #[serde(default, rename = "displayName")]
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct CreatedComment {
    pub id: String,
}

/// One page of a search.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct SearchPage {
    pub issues: Vec<FoundIssue>,
    /// The token of the next page; `None` on the last.
    #[serde(default, rename = "nextPageToken")]
    pub next_page_token: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct FoundIssue {
    pub id: String,
    #[serde(default)]
    fields: FoundFields,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct FoundFields {
    #[serde(default)]
    updated: Option<String>,
    #[serde(default)]
    description: Option<Value>,
}

impl FoundIssue {
    /// The description as an ADF document; `None` when it is empty.
    pub fn description(&self) -> Option<&Value> {
        self.fields.description.as_ref()
    }

    /// When the issue was last updated, as Jira writes it (`2026-12-11T10:00:00.000+0000`); `None` when the answer
    /// had none.
    pub fn updated(&self) -> Option<&str> {
        self.fields.updated.as_deref()
    }
}
