//! A fake Jira Cloud site: an axum server on a free local port that keeps issues in memory. It answers
//! `GET /rest/api/3/myself` with the status and delay the test sets, and the issue calls the server makes: get,
//! create, edit, the transitions to To Do, In Progress and Done (whose screen has a resolution field), the comments of an
//! issue (one page, listed and added), and a search that finds the child issues of an epic (with their descriptions)
//! and ignores the rest of its query (a test can ask it to keep to the `updated` window). An edit of the description
//! answers with the issue when asked for it (`returnIssue`). A test can edit a description as a colleague, and make
//! the fake normalize the ADF it stores. A test can make every issue call answer one status, take its time over
//! creating, refuse one issue's writes with `400` or `403`, or fail them with `500` for a while.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use domain::user::Email;
use serde_json::{Value, json};
use service::jira::JiraSettings;
use service::{Clock, ManualClock};
use tokio::net::TcpListener;

pub const ACCOUNT_ID: &str = "557058:abc";
pub const DISPLAY_NAME: &str = "Eugene Jay";
pub const PROJECT_ID: &str = "10000";

/// The issue types a site has. Creating an issue of another is refused.
const ISSUE_TYPES: [&str; 2] = ["Task", "Bug"];

/// A comment as the fake keeps it.
#[derive(Clone, Debug)]
pub struct FakeComment {
    pub id: String,
    /// The author's display name.
    pub author: String,
    /// The ADF document.
    pub body: Value,
}

impl FakeComment {
    /// The body as Markdown.
    pub fn markdown(&self) -> String {
        jira::adf_to_markdown(&self.body)
    }
}

/// An issue as the fake keeps it.
#[derive(Clone, Debug)]
pub struct FakeIssue {
    pub id: String,
    pub key: String,
    pub issue_type: String,
    pub summary: String,
    /// The ADF document last written, if any.
    pub description: Option<Value>,
    /// `To Do`, `In Progress` or `Done`.
    pub status: String,
    /// The ID of the parent.
    pub parent: Option<String>,
    /// The priority's name.
    pub priority: Option<String>,
    /// `YYYY-MM-DD`.
    pub duedate: Option<String>,
    pub labels: Vec<String>,
    pub comments: Vec<FakeComment>,
    /// When it was last updated, as Jira writes it (`2026-12-11T10:00:00.000+0000`). Set when it is made, and by
    /// [`FakeJira::set_updated`]; the fake doesn't move it on its own writes.
    pub updated: String,
    pub resolution: Option<String>,
    /// How many writes it took: creating, editing and transitioning.
    pub writes: u32,
    /// The names of the fields each edit set.
    pub edits: Vec<Vec<String>>,
    /// Whether its writes answer `400`.
    pub refuses_writes: bool,
    /// Whether its writes answer `403`.
    pub forbids_writes: bool,
    /// Whether its writes answer `500`.
    pub fails_writes: bool,
    /// How many writes it answered `400`, `403` or `500`.
    pub refused: u32,
    /// How long reading its comments takes, in milliseconds.
    pub comments_delay_ms: u64,
}

impl FakeIssue {
    fn category(&self) -> &'static str {
        match self.status.as_str() {
            "To Do" => "new",
            "In Progress" => "indeterminate",
            _ => "done",
        }
    }
}

#[derive(Default)]
struct Shared {
    requests: AtomicUsize,
    /// `0` answers `200`.
    status: AtomicU16,
    delay_ms: AtomicU64,
    /// `0` lets the issue calls through.
    issue_status: AtomicU16,
    create_delay_ms: AtomicU64,
    /// How many creates answer `429` with `Retry-After: 5` (after their delay) before one is made.
    create_rate_limits: AtomicU32,
    /// The fields a create or an edit that sets one of them is refused for, with `400` and Jira's field errors.
    refused_fields: Mutex<Vec<String>>,
    /// Whether the descriptions stored are rewritten the way Jira rewrites ADF (see [`normalize`]).
    normalizes: AtomicBool,
    issues: Mutex<Issues>,
    /// The JQL of each search, oldest first.
    searches: Mutex<Vec<String>>,
    /// The clock a search measures its `updated` window from; `None` ignores the window.
    window_clock: Mutex<Option<Arc<ManualClock>>>,
}

#[derive(Default)]
struct Issues {
    by_id: BTreeMap<String, FakeIssue>,
    last_id: u32,
    last_comment_id: u32,
}

impl Issues {
    fn find(&self, key_or_id: &str) -> Option<&FakeIssue> {
        self.by_id
            .get(key_or_id)
            .or_else(|| self.by_id.values().find(|issue| issue.key == key_or_id))
    }

    /// Adds a comment to the issue with `key_or_id` and returns its ID. The caller has checked the issue exists.
    fn push_comment(&mut self, key_or_id: &str, author: &str, body: Value) -> String {
        self.last_comment_id += 1;
        let id = (20_000 + self.last_comment_id).to_string();
        if let Some(issue) = self.find_mut(key_or_id) {
            issue.comments.push(FakeComment {
                id: id.clone(),
                author: author.to_owned(),
                body,
            });
        }
        id
    }

    fn find_mut(&mut self, key_or_id: &str) -> Option<&mut FakeIssue> {
        let id = self.find(key_or_id)?.id.clone();
        self.by_id.get_mut(&id)
    }

    fn add(&mut self, issue_type: &str, summary: &str, parent: Option<String>) -> FakeIssue {
        self.last_id += 1;
        let id = (10_000 + self.last_id).to_string();
        let issue = FakeIssue {
            key: format!("PROJ-{}", self.last_id),
            id: id.clone(),
            issue_type: issue_type.to_owned(),
            summary: summary.to_owned(),
            description: None,
            status: "To Do".to_owned(),
            parent,
            priority: None,
            duedate: None,
            labels: Vec::new(),
            comments: Vec::new(),
            updated: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string(),
            resolution: None,
            writes: 0,
            edits: Vec::new(),
            refuses_writes: false,
            forbids_writes: false,
            fails_writes: false,
            refused: 0,
            comments_delay_ms: 0,
        };
        self.by_id.insert(id, issue.clone());
        issue
    }
}

pub struct FakeJira {
    /// `http://127.0.0.1:<port>/`, as `url::Url` writes it: the key of the site's rows.
    pub site: String,
    shared: Arc<Shared>,
}

type Fake = State<Arc<Shared>>;

impl Shared {
    fn issues(&self) -> MutexGuard<'_, Issues> {
        self.issues.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn myself(State(shared): Fake) -> impl IntoResponse {
    shared.requests.fetch_add(1, Ordering::SeqCst);
    let delay = shared.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    match shared.status.load(Ordering::SeqCst) {
        0 | 200 => (
            StatusCode::OK,
            axum::Json(json!({ "accountId": ACCOUNT_ID, "displayName": DISPLAY_NAME, "active": true })),
        )
            .into_response(),
        status => StatusCode::from_u16(status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            .into_response(),
    }
}

/// The answer of every issue call while the test has set a status for them.
fn issue_calls_refused(shared: &Shared) -> Option<Response> {
    match shared.issue_status.load(Ordering::SeqCst) {
        0 => None,
        status => Some(
            StatusCode::from_u16(status)
                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
                .into_response(),
        ),
    }
}

fn issue_json(issue: &FakeIssue) -> Value {
    let hierarchy_level = i32::from(issue.issue_type == "Epic");
    let mut fields = json!({
        "summary": issue.summary,
        "description": issue.description,
        "issuetype": { "name": issue.issue_type, "hierarchyLevel": hierarchy_level },
        "project": { "id": PROJECT_ID },
        "status": { "name": issue.status, "statusCategory": { "key": issue.category() } },
        "priority": issue.priority.as_ref().map(|name| json!({ "name": name })),
        "duedate": issue.duedate,
        "labels": issue.labels,
    });
    if let Some(parent) = &issue.parent {
        fields["parent"] = json!({ "id": parent });
    }
    json!({ "id": issue.id, "key": issue.key, "fields": fields })
}

fn bad_request(message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        axum::Json(json!({ "errorMessages": [message] })),
    )
        .into_response()
}

/// Jira's `400` for a write that sets a field the project's screen doesn't have, when the test refuses it.
fn refused_field_answer(shared: &Shared, fields: &serde_json::Map<String, Value>) -> Option<Response> {
    let refused = shared.refused_fields.lock().unwrap_or_else(PoisonError::into_inner);
    let errors: serde_json::Map<String, Value> = refused
        .iter()
        .filter(|name| fields.contains_key(name.as_str()))
        .map(|name| {
            let message = format!("Field '{name}' cannot be set. It is not on the appropriate screen, or unknown.");
            (name.clone(), json!(message))
        })
        .collect();
    (!errors.is_empty()).then(|| {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "errorMessages": [], "errors": errors })),
        )
            .into_response()
    })
}

/// An ADF document as Jira stores it: every node gets a `localId`, and runs of spaces in text are collapsed.
fn normalize(node: &Value) -> Value {
    let mut node = node.clone();
    fn walk(node: &mut Value) {
        let Some(object) = node.as_object_mut() else {
            return;
        };
        if object.get("type").and_then(Value::as_str) != Some("doc") {
            object.insert("attrs".to_owned(), json!({ "localId": "fake-local-id" }));
        }
        if let Some(text) = object.get("text").and_then(Value::as_str) {
            let collapsed = text
                .split(' ')
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            object.insert("text".to_owned(), json!(collapsed));
        }
        if let Some(content) = object.get_mut("content").and_then(Value::as_array_mut) {
            content.iter_mut().for_each(walk);
        }
    }
    walk(&mut node);
    node
}

/// The description to store for `description`: as given, or normalized when the test asks for it.
fn stored(shared: &Shared, description: &Value) -> Value {
    if shared.normalizes.load(Ordering::SeqCst) {
        normalize(description)
    } else {
        description.clone()
    }
}

/// Sets the priority, due date and labels among `fields` on `issue`.
fn set_listed_fields(issue: &mut FakeIssue, fields: &serde_json::Map<String, Value>) {
    for (name, value) in fields {
        match name.as_str() {
            "priority" => issue.priority = value["name"].as_str().map(str::to_owned),
            "duedate" => issue.duedate = value.as_str().map(str::to_owned),
            "labels" => {
                issue.labels = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|label| label.as_str().map(str::to_owned))
                    .collect();
            }
            _ => {}
        }
    }
}

async fn get_issue(State(shared): Fake, Path(key): Path<String>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    match shared.issues().find(&key) {
        Some(issue) => axum::Json(issue_json(issue)).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            axum::Json(json!({ "errorMessages": ["Issue does not exist or you do not have permission to see it."] })),
        )
            .into_response(),
    }
}

async fn create_issue(State(shared): Fake, axum::Json(body): axum::Json<Value>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let delay = shared.create_delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    let limited = shared
        .create_rate_limits
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |left| left.checked_sub(1))
        .is_ok();
    if limited {
        return (StatusCode::TOO_MANY_REQUESTS, [("retry-after", "5")]).into_response();
    }
    let fields = &body["fields"];
    if let Some(refused) = fields
        .as_object()
        .and_then(|fields| refused_field_answer(&shared, fields))
    {
        return refused;
    }
    let issue_type = fields["issuetype"]["name"].as_str().unwrap_or_default();
    if !ISSUE_TYPES.contains(&issue_type) {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "errors": { "issuetype": "The issue type selected is invalid." } })),
        )
            .into_response();
    }
    let mut issues = shared.issues();
    let parent = fields["parent"]["id"].as_str().map(str::to_owned);
    let summary = fields["summary"].as_str().unwrap_or_default();
    let id = issues.add(issue_type, summary, parent).id;
    let Some(issue) = issues.by_id.get_mut(&id) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    issue.description = fields
        .get("description")
        .map(|description| stored(&shared, description));
    set_listed_fields(issue, fields.as_object().unwrap_or(&serde_json::Map::new()));
    issue.writes += 1;
    (
        StatusCode::CREATED,
        axum::Json(json!({ "id": issue.id, "key": issue.key })),
    )
        .into_response()
}

async fn edit_issue(
    State(shared): Fake,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let mut issues = shared.issues();
    let Some(issue) = issues.find_mut(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Some(refused) = body["fields"]
        .as_object()
        .and_then(|fields| refused_field_answer(&shared, fields))
    {
        issue.refused += 1;
        return refused;
    }
    if issue.forbids_writes {
        issue.refused += 1;
        return StatusCode::FORBIDDEN.into_response();
    }
    if issue.fails_writes {
        issue.refused += 1;
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if issue.refuses_writes {
        issue.refused += 1;
        return bad_request("The fake refuses this issue's writes");
    }
    let fields = body["fields"].as_object().cloned().unwrap_or_default();
    for (name, value) in &fields {
        match name.as_str() {
            "summary" => issue.summary = value.as_str().unwrap_or_default().to_owned(),
            "description" => issue.description = (!value.is_null()).then(|| stored(&shared, value)),
            "parent" => issue.parent = value["id"].as_str().map(str::to_owned),
            _ => {}
        }
    }
    set_listed_fields(issue, &fields);
    issue.edits.push(fields.keys().cloned().collect());
    issue.writes += 1;
    if query.get("returnIssue").is_some_and(|value| value == "true") {
        return axum::Json(issue_json(issue)).into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn list_transitions(State(shared): Fake, Path(id): Path<String>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let issues = shared.issues();
    let Some(issue) = issues.find(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let all = [
        ("11", "To Do", "new", json!({})),
        ("21", "In Progress", "indeterminate", json!({})),
        (
            "31",
            "Done",
            "done",
            json!({ "resolution": { "allowedValues": [{ "id": "1", "name": "Done" }, { "id": "2", "name": "Won't Do" }] } }),
        ),
    ];
    let transitions: Vec<Value> = all
        .into_iter()
        .filter(|(_, name, _, _)| *name != issue.status)
        .map(|(id, name, category, fields)| {
            json!({
                "id": id,
                "name": name,
                "to": { "name": name, "statusCategory": { "key": category } },
                "fields": fields,
            })
        })
        .collect();
    axum::Json(json!({ "transitions": transitions })).into_response()
}

async fn transition_issue(
    State(shared): Fake,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let mut issues = shared.issues();
    let Some(issue) = issues.find_mut(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if issue.fails_writes {
        issue.refused += 1;
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if issue.refuses_writes {
        issue.refused += 1;
        return bad_request("The fake refuses this issue's writes");
    }
    issue.status = match body["transition"]["id"].as_str() {
        Some("11") => "To Do",
        Some("21") => "In Progress",
        Some("31") => "Done",
        _ => return bad_request("No such transition"),
    }
    .to_owned();
    issue.resolution = match body["fields"]["resolution"]["id"].as_str() {
        Some("1") => Some("Done".to_owned()),
        Some("2") => Some("Won't Do".to_owned()),
        _ => None,
    };
    issue.writes += 1;
    StatusCode::NO_CONTENT.into_response()
}

async fn list_comments(State(shared): Fake, Path(id): Path<String>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let delay = shared.issues().find(&id).map_or(0, |issue| issue.comments_delay_ms);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    let issues = shared.issues();
    let Some(issue) = issues.find(&id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let comments: Vec<Value> = issue
        .comments
        .iter()
        .map(|comment| json!({ "id": comment.id, "author": { "displayName": comment.author }, "body": comment.body }))
        .collect();
    axum::Json(json!({ "comments": comments, "total": comments.len() })).into_response()
}

async fn add_comment(State(shared): Fake, Path(id): Path<String>, axum::Json(body): axum::Json<Value>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let mut issues = shared.issues();
    let Some(key) = issues.find(&id).map(|issue| issue.key.clone()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let created = issues.push_comment(&key, DISPLAY_NAME, body["body"].clone());
    (StatusCode::CREATED, axum::Json(json!({ "id": created }))).into_response()
}

/// When the `updated >= "-<N>m"` window of `jql` starts, in milliseconds, if the test asked for windows to be honoured
/// and the query has one.
fn window_start(shared: &Shared, jql: &str) -> Option<i64> {
    let clock = shared
        .window_clock
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()?;
    let minutes: i64 = jql.split_once("updated >= \"-")?.1.split_once("m\"")?.0.parse().ok()?;
    Some(clock.now().as_millis() - minutes * 60_000)
}

/// An issue's `updated` in milliseconds, if it reads as Jira writes it.
fn updated_millis(updated: &str) -> Option<i64> {
    chrono::DateTime::parse_from_str(updated, "%Y-%m-%dT%H:%M:%S%.f%z")
        .ok()
        .map(|time| time.timestamp_millis())
}

/// Finds the child issues of the epic named by `parent = <id>` in the query, the oldest update first, whatever else
/// the query says. The `updated >= "-<N>m"` window is ignored (so a test shows what the poll's dedup does), unless the
/// test asked for it with [`FakeJira::honour_windows`]. Answers each issue's `updated`.
async fn search_issues(State(shared): Fake, axum::Json(body): axum::Json<Value>) -> Response {
    if let Some(refused) = issue_calls_refused(&shared) {
        return refused;
    }
    let jql = body["jql"].as_str().unwrap_or_default();
    let parent = jql
        .strip_prefix("parent = ")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_default();
    shared
        .searches
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(jql.to_owned());
    let since = window_start(&shared, jql);
    let issues = shared.issues();
    let mut children: Vec<&FakeIssue> = issues
        .by_id
        .values()
        .filter(|issue| issue.parent.as_deref() == Some(parent))
        .filter(|issue| since.is_none_or(|since| updated_millis(&issue.updated).is_none_or(|at| at >= since)))
        .collect();
    children.sort_by(|a, b| a.updated.cmp(&b.updated));
    let found: Vec<Value> = children
        .into_iter()
        .map(
            |issue| json!({ "id": issue.id, "fields": { "updated": issue.updated, "description": issue.description } }),
        )
        .collect();
    axum::Json(json!({ "issues": found })).into_response()
}

impl FakeJira {
    pub async fn start() -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let app = Router::new()
            .route("/rest/api/3/myself", get(myself))
            .route("/rest/api/3/issue", post(create_issue))
            .route("/rest/api/3/issue/{id}", get(get_issue).put(edit_issue))
            .route(
                "/rest/api/3/issue/{id}/transitions",
                get(list_transitions).post(transition_issue),
            )
            .route("/rest/api/3/issue/{id}/comment", get(list_comments).post(add_comment))
            .route("/rest/api/3/search/jql", post(search_issues))
            .with_state(shared.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let site = format!("http://{}/", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self { site, shared })
    }

    /// The settings of a server that talks to this site, for the sync owned by the account with `owner`'s email.
    pub fn settings(&self, owner: &str) -> Result<JiraSettings> {
        let client = jira::Client::new(
            url::Url::parse(&self.site)?,
            "bot@example.test".to_owned(),
            "fake-api-token".to_owned(),
        )?;
        Ok(JiraSettings::new(
            Arc::new(client),
            self.site.clone(),
            Email::parse(owner)?,
        ))
    }

    /// How many requests the site has answered or is answering to `myself`.
    pub fn requests(&self) -> usize {
        self.shared.requests.load(Ordering::SeqCst)
    }

    /// Answers `myself` with `status` from now on.
    pub fn answer_with(&self, status: u16) {
        self.shared.status.store(status, Ordering::SeqCst);
    }

    /// Takes `delay` to answer `myself` from now on.
    pub fn answer_after(&self, delay: Duration) {
        self.shared
            .delay_ms
            .store(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// Answers every issue call with `status` from now on; `0` lets them through again.
    pub fn answer_issue_calls_with(&self, status: u16) {
        self.shared.issue_status.store(status, Ordering::SeqCst);
    }

    /// Takes `delay` to create an issue from now on.
    pub fn create_after(&self, delay: Duration) {
        self.shared
            .create_delay_ms
            .store(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }

    /// Makes the next `times` creates answer `429` with `Retry-After: 5`, each after the create delay.
    pub fn rate_limit_creates(&self, times: u32) {
        self.shared.create_rate_limits.store(times, Ordering::SeqCst);
    }

    /// Makes every create or edit that sets one of `fields` (such as `priority`) answer `400` with Jira's field
    /// error for it, until called again.
    pub fn refuse_fields(&self, fields: &[&str]) {
        *self
            .shared
            .refused_fields
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = fields.iter().map(|field| (*field).to_owned()).collect();
    }

    /// Adds an epic and returns its key.
    pub fn add_epic(&self, summary: &str) -> String {
        self.shared.issues().add("Epic", summary, None).key
    }

    /// Adds an issue that isn't an epic, with no parent, and returns its key.
    pub fn add_task(&self, summary: &str) -> String {
        self.shared.issues().add("Task", summary, None).key
    }

    /// The ID of the issue with `key`.
    pub fn id_of(&self, key: &str) -> Result<String> {
        Ok(self.issue(key)?.id)
    }

    /// The issue with `key`.
    pub fn issue(&self, key: &str) -> Result<FakeIssue> {
        self.shared
            .issues()
            .find(key)
            .cloned()
            .with_context(|| format!("the fake has no issue {key}"))
    }

    /// Every issue whose parent is `epic_key`, by key.
    pub fn children_of(&self, epic_key: &str) -> Result<Vec<FakeIssue>> {
        let epic = self.issue(epic_key)?;
        let issues = self.shared.issues();
        let mut children: Vec<FakeIssue> = issues
            .by_id
            .values()
            .filter(|issue| issue.parent.as_deref() == Some(epic.id.as_str()))
            .cloned()
            .collect();
        children.sort_by_key(|issue| issue.id.clone());
        Ok(children)
    }

    /// How many issues the site has that aren't epics.
    pub fn issue_count(&self) -> usize {
        self.shared
            .issues()
            .by_id
            .values()
            .filter(|issue| issue.issue_type != "Epic")
            .count()
    }

    /// How many writes the site has taken, over every issue.
    pub fn writes(&self) -> u32 {
        self.shared.issues().by_id.values().map(|issue| issue.writes).sum()
    }

    /// Makes the writes to the issue with `key` answer `400` from now on.
    pub fn refuse_writes_to(&self, key: &str) -> Result<()> {
        self.shared
            .issues()
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .refuses_writes = true;
        Ok(())
    }

    /// Makes the writes to the issue with `key` answer `403` from now on.
    pub fn forbid_writes_to(&self, key: &str) -> Result<()> {
        self.shared
            .issues()
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .forbids_writes = true;
        Ok(())
    }

    /// Makes the writes to the issue with `key` answer `500` from now on.
    pub fn fail_writes_to(&self, key: &str) -> Result<()> {
        self.shared
            .issues()
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .fails_writes = true;
        Ok(())
    }

    /// Lets the writes to the issue with `key` through again after [`Self::fail_writes_to`].
    pub fn stop_failing_writes_to(&self, key: &str) -> Result<()> {
        self.shared
            .issues()
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .fails_writes = false;
        Ok(())
    }

    /// Adds `label` to the issue with `key`, as a colleague in Jira would.
    pub fn add_label(&self, key: &str, label: &str) -> Result<()> {
        self.shared
            .issues()
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .labels
            .push(label.to_owned());
        Ok(())
    }

    /// Adds a comment by `author` with `text` to the issue with `key`, as a colleague in Jira would.
    pub fn add_comment_by(&self, key: &str, author: &str, text: &str) -> Result<()> {
        let body = jira::markdown_to_adf(text);
        let mut issues = self.shared.issues();
        issues
            .find(key)
            .with_context(|| format!("the fake has no issue {key}"))?;
        issues.push_comment(key, author, body);
        Ok(())
    }

    /// Takes `delay` to read the comments of the issue with `key` from now on.
    pub fn comments_after(&self, key: &str, delay: Duration) -> Result<()> {
        let mut issues = self.shared.issues();
        issues
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .comments_delay_ms = u64::try_from(delay.as_millis()).unwrap_or(u64::MAX);
        Ok(())
    }

    /// Makes a search keep only the issues updated within its `updated >= "-<N>m"` window, counted back from `clock`'s
    /// time, from now on. Off until called, so a test not about the window sees every issue.
    pub fn honour_windows(&self, clock: Arc<ManualClock>) {
        *self.shared.window_clock.lock().unwrap_or_else(PoisonError::into_inner) = Some(clock);
    }

    /// The JQL of the last search, if there was one.
    pub fn last_search(&self) -> Option<String> {
        self.shared
            .searches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .last()
            .cloned()
    }

    /// Sets when the issue with `key` was last updated, as Jira writes it.
    pub fn set_updated(&self, key: &str, updated: &str) -> Result<()> {
        let mut issues = self.shared.issues();
        issues
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?
            .updated = updated.to_owned();
        Ok(())
    }

    /// Makes the fake store the descriptions it is given rewritten the way Jira may rewrite ADF: from now on.
    pub fn normalize_descriptions(&self) {
        self.shared.normalizes.store(true, Ordering::SeqCst);
    }

    /// Replaces the description of the issue with `key` by `markdown`, as a colleague in Jira would, and moves its
    /// update time to now. Doesn't count as a write of the sync.
    pub fn edit_description_by_colleague(&self, key: &str, markdown: &str) -> Result<()> {
        let mut issues = self.shared.issues();
        let issue = issues
            .find_mut(key)
            .with_context(|| format!("the fake has no issue {key}"))?;
        issue.description = Some(jira::markdown_to_adf(markdown));
        issue.updated = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string();
        Ok(())
    }

    /// Deletes the issue with `key`.
    pub fn delete_issue(&self, key: &str) -> Result<()> {
        let id = self.id_of(key)?;
        self.shared.issues().by_id.remove(&id);
        Ok(())
    }
}
