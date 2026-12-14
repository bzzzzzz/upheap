//! Linking a heap to a Jira epic and pushing its items, against an in-memory fake Jira.

mod common;

use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::fake_jira::FakeJira;
use common::{TestApp, TestResponse};
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};
use service::Clock;

const TOKEN: &str = "tick-test-token-0123456789abcdef-0123456789";
const OWNER: &str = "owner@example.test";

/// A server with the fake Jira, whose owner is `OWNER`, and a shared heap the owner administers, with an epic.
struct World {
    app: TestApp,
    jira: FakeJira,
    session: String,
    team_id: String,
    heap_id: String,
    heap_url: String,
    epic: String,
}

async fn world() -> Result<World> {
    let base = TestApp::start().await?;
    let (session, _) = base.register(OWNER).await?;
    let jira = FakeJira::start().await?;
    let app = base.with_tick(Some(TOKEN), Some(jira.settings(OWNER)?));
    let (team_id, heap_id) = app.shared_heap(&session).await?;
    let heap_url = app.heap_url(&heap_id).await?;
    let epic = jira.add_epic("The epic");
    Ok(World {
        app,
        jira,
        session,
        team_id,
        heap_id,
        heap_url,
        epic,
    })
}

impl World {
    async fn link(&self) -> Result<TestResponse> {
        self.link_to(&self.epic, None).await
    }

    async fn link_to(&self, epic: &str, issue_type: Option<&str>) -> Result<TestResponse> {
        let mut body = json!({ "epic_key": epic });
        if let Some(issue_type) = issue_type {
            body["issue_type"] = json!(issue_type);
        }
        self.app
            .send(
                Method::PUT,
                &format!("{}/jira", self.heap_url),
                Some(&self.session),
                Some(body),
            )
            .await
    }

    /// Links the heap with `body` as the request, from a client in the time zone `zone`.
    async fn link_with(&self, body: Value, zone: &str) -> Result<TestResponse> {
        self.app
            .send_with(
                Method::PUT,
                &format!("{}/jira", self.heap_url),
                Some(&self.session),
                Some(body),
                &[common::CSRF, ("time-zone", zone)],
            )
            .await
    }

    async fn unlink(&self) -> Result<TestResponse> {
        self.app
            .send(
                Method::DELETE,
                &format!("{}/jira", self.heap_url),
                Some(&self.session),
                None,
            )
            .await
    }

    async fn sync(&self) -> Result<TestResponse> {
        self.app
            .send(
                Method::POST,
                &format!("{}/jira/sync", self.heap_url),
                Some(&self.session),
                None,
            )
            .await
    }

    async fn tick(&self) -> Result<Value> {
        let authorization = format!("Bearer {TOKEN}");
        let response = self
            .app
            .send_with(
                Method::POST,
                "/internal/tick",
                None,
                None,
                &[("authorization", &authorization)],
            )
            .await?;
        anyhow::ensure!(response.status == StatusCode::OK, "tick failed: {}", response.body);
        Ok(response.body["jobs"][0].clone())
    }

    async fn heap(&self) -> Result<Value> {
        let response = self
            .app
            .send(Method::GET, &self.heap_url, Some(&self.session), None)
            .await?;
        Ok(response.body)
    }

    async fn add_item(&self, title: &str, context: Option<&str>) -> Result<String> {
        let mut body = json!({ "title": title });
        if let Some(context) = context {
            body["description"] = json!(context);
        }
        let created = self.app.new_item(&self.session, &self.heap_id, body).await?;
        Ok(created["key"].as_str().context("item has no key")?.to_owned())
    }

    async fn edit_item(&self, key: &str, body: Value) -> Result<()> {
        let path = format!("{}/items/{key}", self.heap_url);
        let item = self.app.send(Method::GET, &path, Some(&self.session), None).await?;
        let edited = self
            .app
            .patch(&self.session, &path, &item.body["version"], body)
            .await?;
        anyhow::ensure!(edited.status == StatusCode::OK, "edit failed: {}", edited.body);
        Ok(())
    }

    async fn add_step(&self, key: &str, title: &str) -> Result<()> {
        let added = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/steps", self.heap_url),
                Some(&self.session),
                Some(json!({ "title": title })),
            )
            .await?;
        anyhow::ensure!(added.status == StatusCode::CREATED, "add step failed: {}", added.body);
        Ok(())
    }

    /// Sets the state of step `number` (counted from 1) of the item to `state`.
    async fn set_step(&self, key: &str, number: usize, state: &str) -> Result<()> {
        let path = format!("{}/items/{key}", self.heap_url);
        let item = self.app.send(Method::GET, &path, Some(&self.session), None).await?;
        let version = item.body["steps"][number - 1]["version"].clone();
        let saved = self
            .app
            .patch(
                &self.session,
                &format!("{path}/steps/{number}"),
                &version,
                json!({ "state": state }),
            )
            .await?;
        anyhow::ensure!(saved.status == StatusCode::OK, "step edit failed: {}", saved.body);
        Ok(())
    }

    /// The Jira issues under the epic, by creation.
    fn children(&self) -> Result<Vec<common::fake_jira::FakeIssue>> {
        self.jira.children_of(&self.epic)
    }
}

/// Every text of an ADF document, in order.
fn texts(adf: &Value) -> Vec<String> {
    fn walk(node: &Value, found: &mut Vec<String>) {
        if let Some(text) = node["text"].as_str() {
            found.push(text.to_owned());
        }
        for child in node["content"].as_array().into_iter().flatten() {
            walk(child, found);
        }
    }
    let mut found = Vec::new();
    walk(adf, &mut found);
    found
}

/// The issue of the item titled `title`.
fn issue_of(w: &World, title: &str) -> Result<common::fake_jira::FakeIssue> {
    w.children()?
        .into_iter()
        .find(|issue| issue.summary == title)
        .with_context(|| format!("no issue {title}"))
}

fn doc(text: &str) -> Value {
    json!({ "type": "doc", "version": 1, "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }] })
}

#[gtest]
#[tokio::test]
async fn the_owner_links_a_heap_and_every_member_sees_the_link() -> Result<()> {
    let w = world().await?;

    let linked = w.link_to(&w.epic.to_lowercase(), None).await?;
    let read = w.heap().await?;

    expect_that!(linked.status, eq(StatusCode::OK));
    let expected = json!({
        "epic_key": w.epic,
        "url": format!("{}browse/{}", w.jira.site, w.epic),
        "last_pass_at": null,
        "last_error": null,
    });
    expect_that!(linked.body["jira_link"], eq(&expected));
    expect_that!(read["jira_link"], eq(&expected));
    expect_that!(linked.body["id"], eq(&json!(w.heap_id)));
    let audit = w.app.audit_entries(&w.heap_id).await?;
    let entry = audit.iter().find(|(action, _)| action == "jira_linked");
    expect_that!(
        entry.map(|(_, diff)| diff.clone()),
        some(eq(&json!({ "jira_epic": { "before": null, "after": w.epic } })))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn only_the_owner_with_configure_heap_may_link_unlink_and_sync() -> Result<()> {
    let w = world().await?;
    let (other, _) = w.app.register("other@example.test").await?;
    let me = w.app.send(Method::GET, "/api/v1/me", Some(&other), None).await?;
    let other_id = me.body["user"]["id"].as_str().context("no id")?.to_owned();
    w.app.add_member(&w.team_id, &other_id, Role::Admin).await?;
    let jira_path = format!("{}/jira", w.heap_url);

    let admin_link = w
        .app
        .send(
            Method::PUT,
            &jira_path,
            Some(&other),
            Some(json!({ "epic_key": w.epic })),
        )
        .await?;
    let admin_unlink = w.app.send(Method::DELETE, &jira_path, Some(&other), None).await?;
    let admin_sync = w
        .app
        .send(Method::POST, &format!("{jira_path}/sync"), Some(&other), None)
        .await?;
    w.app
        .set_member_role(&w.team_id, &me_id(&w).await?, Role::Member)
        .await?;
    let member_link = w.link().await?;

    expect_that!(admin_link.status, eq(StatusCode::FORBIDDEN));
    expect_that!(admin_unlink.status, eq(StatusCode::FORBIDDEN));
    expect_that!(admin_sync.status, eq(StatusCode::FORBIDDEN));
    expect_that!(member_link.status, eq(StatusCode::FORBIDDEN));
    Ok(())
}

async fn me_id(w: &World) -> Result<String> {
    let me = w.app.send(Method::GET, "/api/v1/me", Some(&w.session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("no id")?.to_owned())
}

#[gtest]
#[tokio::test]
async fn an_issue_that_is_not_an_epic_or_not_there_is_refused() -> Result<()> {
    let w = world().await?;
    let task = w.jira.add_task("Not an epic");

    let not_an_epic = w.link_to(&task, None).await?;
    let unknown = w.link_to("NOPE-1", None).await?;

    expect_that!(not_an_epic.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(not_an_epic.body["code"], eq(&json!("jira_not_an_epic")));
    expect_that!(
        not_an_epic.body["title"],
        eq(&json!(format!("{task} is a Task, not an epic")))
    );
    expect_that!(unknown.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(unknown.body["code"], eq(&json!("jira_epic_not_found")));
    expect_that!(
        unknown.body["title"],
        eq(&json!("Jira has no issue NOPE-1, or the account can't see it"))
    );
    expect_that!(w.heap().await?["jira_link"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn jira_off_answers_not_found() -> Result<()> {
    let app = TestApp::start().await?;
    let (session, _) = app.register(OWNER).await?;
    let (_, heap) = app.shared_heap(&session).await?;
    let url = format!("{}/jira", app.heap_url(&heap).await?);

    let link = app
        .send(Method::PUT, &url, Some(&session), Some(json!({ "epic_key": "PROJ-1" })))
        .await?;
    let unlink = app.send(Method::DELETE, &url, Some(&session), None).await?;
    let sync = app
        .send(Method::POST, &format!("{url}/sync"), Some(&session), None)
        .await?;

    expect_that!(link.status, eq(StatusCode::NOT_FOUND));
    expect_that!(unlink.status, eq(StatusCode::NOT_FOUND));
    expect_that!(sync.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_tick_makes_one_issue_per_open_item_and_a_second_tick_writes_nothing() -> Result<()> {
    let w = world().await?;
    w.add_item("First", Some("Why **and** how")).await?;
    w.add_item("Second", None).await?;
    let closed = w.add_item("Closed", None).await?;
    w.edit_item(&closed, json!({ "state": "done" })).await?;
    w.link().await?;

    let first = w.tick().await?;
    let writes = w.jira.writes();
    let second = w.tick().await?;

    expect_that!(first["outcome"], eq(&json!("ran")));
    expect_that!(second["outcome"], eq(&json!("ran")));
    let children = w.children()?;
    expect_that!(
        children.iter().map(|issue| issue.summary.as_str()).collect::<Vec<_>>(),
        unordered_elements_are![eq(&"First"), eq(&"Second")]
    );
    let first_issue = children
        .iter()
        .find(|issue| issue.summary == "First")
        .context("no First")?;
    expect_that!(first_issue.issue_type, eq("Task"));
    expect_that!(first_issue.status, eq("To Do"));
    let first_description = first_issue.description.clone().context("no description")?;
    expect_that!(
        first_description["content"][0],
        eq(&json!({
            "type": "paragraph",
            "content": [
                { "type": "text", "text": "Why " },
                { "type": "text", "text": "and", "marks": [{ "type": "strong" }] },
                { "type": "text", "text": " how" },
            ],
        }))
    );
    let second_issue = children
        .iter()
        .find(|issue| issue.summary == "Second")
        .context("no Second")?;
    let second_description = second_issue.description.clone().context("no description")?;
    expect_that!(second_description["content"][0], eq(&json!({ "type": "rule" })));
    expect_that!(w.jira.writes(), eq(writes));
    let heap = w.heap().await?;
    expect_that!(heap["jira_link"]["last_pass_at"], not(eq(&Value::Null)));
    expect_that!(heap["jira_link"]["last_error"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_change_to_an_item_writes_only_what_changed() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Rotate", Some("Old context")).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = w.children()?.first().context("no issue")?.key.clone();

    w.edit_item(&key, json!({ "title": "Rotate the certs" })).await?;
    w.tick().await?;
    let titled = w.jira.issue(&issue_key)?;
    w.edit_item(&key, json!({ "description": "New context" })).await?;
    w.tick().await?;
    let described = w.jira.issue(&issue_key)?;
    w.edit_item(&key, json!({ "state": "in_progress" })).await?;
    w.tick().await?;
    let started = w.jira.issue(&issue_key)?;
    w.edit_item(&key, json!({ "state": "done" })).await?;
    w.tick().await?;
    let done = w.jira.issue(&issue_key)?;

    expect_that!(titled.summary, eq("Rotate the certs"));
    expect_that!(titled.edits, eq(&vec![vec!["summary".to_owned()]]));
    expect_that!(
        described
            .description
            .map(|description| description["content"][0].clone()),
        some(eq(&doc("New context")["content"][0]))
    );
    expect_that!(
        described.edits,
        eq(&vec![vec!["summary".to_owned()], vec!["description".to_owned()]])
    );
    expect_that!(started.status, eq("In Progress"));
    expect_that!(started.resolution, none());
    expect_that!(done.status, eq("Done"));
    expect_that!(done.resolution, some(eq("Done")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn wont_do_closes_the_issue_with_that_resolution() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Skip it", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = w.children()?.first().context("no issue")?.key.clone();

    w.edit_item(&key, json!({ "state": "wont_do" })).await?;
    w.tick().await?;

    let issue = w.jira.issue(&issue_key)?;
    expect_that!(issue.status, eq("Done"));
    expect_that!(issue.resolution, some(eq("Won't Do")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_new_item_is_created_on_the_next_tick() -> Result<()> {
    let w = world().await?;
    w.link().await?;
    w.tick().await?;
    expect_that!(w.children()?, is_empty());

    w.add_item("Later", None).await?;
    w.tick().await?;

    expect_that!(
        w.children()?
            .iter()
            .map(|issue| issue.summary.as_str())
            .collect::<Vec<_>>(),
        elements_are![eq(&"Later")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unlinking_stops_the_mirror_and_linking_again_makes_no_duplicates() -> Result<()> {
    let w = world().await?;
    w.add_item("Only", None).await?;
    w.link().await?;
    w.tick().await?;
    let other_epic = w.jira.add_epic("Another");

    let unlinked = w.unlink().await?;
    let again = w.unlink().await?;
    let gone = w.heap().await?;
    w.add_item("Unmirrored", None).await?;
    w.tick().await?;
    let relinked = w.link_to(&other_epic, None).await?;
    w.tick().await?;

    expect_that!(unlinked.status, eq(StatusCode::NO_CONTENT));
    expect_that!(again.status, eq(StatusCode::NOT_FOUND));
    expect_that!(gone["jira_link"], eq(&Value::Null));
    expect_that!(relinked.status, eq(StatusCode::OK));
    expect_that!(w.jira.issue_count(), eq(2));
    let under_other = w.jira.children_of(&other_epic)?;
    expect_that!(
        under_other
            .iter()
            .map(|issue| issue.summary.as_str())
            .collect::<Vec<_>>(),
        unordered_elements_are![eq(&"Only"), eq(&"Unmirrored")]
    );
    expect_that!(w.children()?, is_empty());
    let audit = w.app.audit_entries(&w.heap_id).await?;
    let actions: Vec<&str> = audit.iter().map(|(action, _)| action.as_str()).collect();
    expect_that!(
        actions.iter().filter(|a| a.starts_with("jira_")).collect::<Vec<_>>(),
        elements_are![eq(&&"jira_linked"), eq(&&"jira_unlinked"), eq(&&"jira_linked")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_issue_deleted_in_jira_is_not_made_again() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Doomed", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = w.children()?.first().context("no issue")?.key.clone();
    w.jira.delete_issue(&issue_key)?;

    w.edit_item(&key, json!({ "title": "Still here" })).await?;
    w.tick().await?;
    w.tick().await?;

    expect_that!(w.jira.issue_count(), eq(0));
    expect_that!(w.heap().await?["jira_link"]["last_error"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_owner_who_lost_access_pushes_nothing_until_it_is_back() -> Result<()> {
    let w = world().await?;
    w.add_item("Waiting", None).await?;
    w.link().await?;
    let owner_id = me_id(&w).await?;
    // A second admin keeps the team's access to the heap, so only the owner's ConfigureHeap goes.
    let (other, _) = w.app.register("other@example.test").await?;
    let other_id = w.app.send(Method::GET, "/api/v1/me", Some(&other), None).await?.body["user"]["id"]
        .as_str()
        .context("no id")?
        .to_owned();
    w.app.add_member(&w.team_id, &other_id, Role::Admin).await?;
    w.app.set_member_role(&w.team_id, &owner_id, Role::Member).await?;

    w.tick().await?;
    let lost = w.heap().await?;
    let writes = w.jira.writes();
    w.app.set_member_role(&w.team_id, &owner_id, Role::Admin).await?;
    w.tick().await?;

    expect_that!(writes, eq(0));
    expect_that!(
        lost["jira_link"]["last_error"],
        eq(&json!("the owner lost access to the heap"))
    );
    expect_that!(w.children()?.len(), eq(1));
    expect_that!(w.heap().await?["jira_link"]["last_error"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn one_item_refused_by_jira_does_not_stop_the_others_and_stops_being_read_at_five_attempts() -> Result<()> {
    let w = world().await?;
    let bad = w.add_item("Bad", None).await?;
    w.add_item("Good", None).await?;
    w.link().await?;
    w.tick().await?;
    let bad_issue = w
        .children()?
        .into_iter()
        .find(|issue| issue.summary == "Bad")
        .context("no Bad")?;
    w.jira.refuse_writes_to(&bad_issue.key)?;
    w.edit_item(&bad, json!({ "title": "Worse" })).await?;
    w.add_item("Third", None).await?;

    w.tick().await?;
    let after_one = w.heap().await?;
    for _ in 0..4 {
        w.tick().await?;
    }
    let refused = w.jira.issue(&bad_issue.key)?.refused;
    w.tick().await?;

    expect_that!(
        w.children()?
            .iter()
            .map(|issue| issue.summary.as_str())
            .collect::<Vec<_>>(),
        unordered_elements_are![eq(&"Bad"), eq(&"Good"), eq(&"Third")]
    );
    let error = after_one["jira_link"]["last_error"].as_str().unwrap_or_default();
    expect_that!(error, starts_with(format!("{}: ", bad_issue.key)));
    expect_that!(error, contains_substring("The fake refuses this issue's writes"));
    expect_that!(after_one["jira_link"]["last_pass_at"], not(eq(&Value::Null)));
    expect_that!(refused, eq(5));
    expect_that!(w.jira.issue(&bad_issue.key)?.refused, eq(5));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_wrong_issue_type_shows_as_the_first_pushs_error() -> Result<()> {
    let w = world().await?;
    w.add_item("Typed", None).await?;
    w.link_to(&w.epic, Some("Nonsense")).await?;

    w.tick().await?;

    let error = w.heap().await?["jira_link"]["last_error"].clone();
    expect_that!(
        error.as_str().unwrap_or_default(),
        contains_substring("issuetype: The issue type selected is invalid.")
    );
    expect_that!(w.jira.issue_count(), eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sync_pushes_now_and_answers_with_the_counts() -> Result<()> {
    let w = world().await?;
    w.add_item("One", None).await?;
    w.add_item("Two", None).await?;
    w.link().await?;

    let synced = w.sync().await?;
    let again = w.sync().await?;

    expect_that!(synced.status, eq(StatusCode::OK));
    expect_that!(synced.body, eq(&json!({ "pushed": 2, "failed": 0, "left": 0 })));
    expect_that!(again.body, eq(&json!({ "pushed": 0, "failed": 0, "left": 0 })));
    expect_that!(w.children()?.len(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sync_while_the_job_is_held_is_a_conflict_and_on_an_unlinked_heap_not_found() -> Result<()> {
    let w = world().await?;
    let unlinked = w.sync().await?;
    w.link().await?;
    w.app.hold_tick_job("jira").await?;

    let busy = w.sync().await?;

    expect_that!(unlinked.status, eq(StatusCode::NOT_FOUND));
    expect_that!(busy.status, eq(StatusCode::CONFLICT));
    expect_that!(busy.body["code"], eq(&json!("jira_sync_running")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sync_fails_with_jira_unavailable_when_the_account_is_refused() -> Result<()> {
    let w = world().await?;
    w.link().await?;
    w.jira.answer_with(401);

    let failed = w.sync().await?;

    expect_that!(failed.status, eq(StatusCode::BAD_GATEWAY));
    expect_that!(failed.body["code"], eq(&json!("jira_unavailable")));
    expect_that!(failed.body["title"], eq(&json!("Jira refused the token")));
    Ok(())
}

/// Adds `title` as a bad-weather item to a heap and returns the Jira issue made for it by the first tick.
async fn bad_item(w: &World, title: &str) -> Result<(String, common::fake_jira::FakeIssue)> {
    let key = w.add_item(title, None).await?;
    w.link().await?;
    w.tick().await?;
    let issue = w
        .children()?
        .into_iter()
        .find(|issue| issue.summary == title)
        .context("no issue")?;
    Ok((key, issue))
}

#[gtest]
#[tokio::test]
async fn a_rate_limited_jira_does_not_burn_attempts_shows_on_the_link_and_the_next_tick_pushes() -> Result<()> {
    let w = world().await?;
    w.add_item("Patient", None).await?;
    w.link().await?;
    w.jira.answer_issue_calls_with(429);

    let mut errors = Vec::new();
    for _ in 0..6 {
        errors.push(w.tick().await?["error"].clone());
    }
    let shown = w.heap().await?;
    w.jira.answer_issue_calls_with(0);
    w.tick().await?;

    expect_that!(
        errors[5].as_str().unwrap_or_default(),
        contains_substring("rate limiting")
    );
    expect_that!(
        shown["jira_link"]["last_error"].as_str().unwrap_or_default(),
        contains_substring("rate limiting")
    );
    expect_that!(w.children()?.len(), eq(1));
    expect_that!(w.heap().await?["jira_link"]["last_error"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_5xx_to_a_write_counts_an_attempt_so_one_item_cannot_stall_the_outbox_for_ever() -> Result<()> {
    let w = world().await?;
    let (bad, issue) = bad_item(&w, "Bad").await?;
    w.jira.fail_writes_to(&issue.key)?;
    w.edit_item(&bad, json!({ "title": "Worse" })).await?;
    w.add_item("Good", None).await?;

    let first = w.tick().await?;
    let shown = w.heap().await?;
    for _ in 0..4 {
        w.tick().await?;
    }
    let sixth = w.tick().await?;

    expect_that!(first["error"].as_str().unwrap_or_default(), contains_substring("500"));
    expect_that!(
        shown["jira_link"]["last_error"].as_str().unwrap_or_default(),
        starts_with(format!("{}: ", issue.key))
    );
    expect_that!(w.jira.issue(&issue.key)?.refused, eq(5));
    expect_that!(sixth["error"], eq(&Value::Null));
    expect_that!(w.children()?.len(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_pass_that_only_dropped_rows_keeps_the_error_while_another_row_has_failed() -> Result<()> {
    let w = world().await?;
    let (bad, issue) = bad_item(&w, "Bad").await?;
    w.jira.refuse_writes_to(&issue.key)?;
    w.edit_item(&bad, json!({ "title": "Worse" })).await?;
    for _ in 0..5 {
        w.tick().await?;
    }
    let gone = w.add_item("Closed before it was made", None).await?;
    w.edit_item(&gone, json!({ "state": "wont_do" })).await?;

    w.tick().await?;

    let error = w.heap().await?["jira_link"]["last_error"].clone();
    expect_that!(
        error.as_str().unwrap_or_default(),
        starts_with(format!("{}: ", issue.key))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_create_that_outlives_the_budget_keeps_the_lease_so_no_second_issue_is_made() -> Result<()> {
    let w = world().await?;
    w.add_item("Slow", None).await?;
    w.link().await?;
    // 9 s, a 429 asking for 5 s, 9 s again: the create ends at 23 s, after the 20 s budget.
    w.jira.create_after(Duration::from_secs(9));
    w.jira.rate_limit_creates(1);

    let job = w.tick().await?;
    let during = w.sync().await?;
    tokio::time::sleep(Duration::from_secs(5)).await;
    w.jira.create_after(Duration::ZERO);
    let after = w.sync().await?;

    expect_that!(job["error"].as_str().unwrap_or_default(), contains_substring("budget"));
    expect_that!(during.status, eq(StatusCode::CONFLICT));
    expect_that!(after.status, eq(StatusCode::CONFLICT));
    expect_that!(w.jira.issue_count(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_forbidden_item_counts_an_attempt_and_the_others_go_on() -> Result<()> {
    let w = world().await?;
    let (bad, issue) = bad_item(&w, "Bad").await?;
    w.add_item("Good", None).await?;
    w.jira.forbid_writes_to(&issue.key)?;
    w.edit_item(&bad, json!({ "title": "Worse" })).await?;

    let job = w.tick().await?;
    let shown = w.heap().await?;

    expect_that!(job["error"], eq(&Value::Null));
    expect_that!(
        shown["jira_link"]["last_error"].as_str().unwrap_or_default(),
        starts_with(format!("{}: ", issue.key))
    );
    expect_that!(w.children()?.len(), eq(2));
    expect_that!(w.jira.issue(&issue.key)?.refused, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_account_check_refused_with_403_is_refused() -> Result<()> {
    let w = world().await?;
    w.jira.answer_with(403);

    let job = w.tick().await?;

    expect_that!(job["error"], eq(&json!("Jira refused the token")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_whose_owner_lost_access_does_not_starve_another_heap() -> Result<()> {
    let w = world().await?;
    let owner_id = me_id(&w).await?;
    let (other, _) = w.app.register("other@example.test").await?;
    let other_id = w.app.send(Method::GET, "/api/v1/me", Some(&other), None).await?.body["user"]["id"]
        .as_str()
        .context("no id")?
        .to_owned();
    w.app.add_member(&w.team_id, &other_id, Role::Admin).await?;
    // More held rows than a pass reads, all older than the other heap's.
    for n in 0..51 {
        w.add_item(&format!("Held {n}"), None).await?;
    }
    w.link().await?;
    w.app.set_member_role(&w.team_id, &owner_id, Role::Member).await?;
    w.app.clock.advance(domain::Duration::from_minutes(1));
    let (_, second_heap) = w.app.shared_heap(&w.session).await?;
    let second_url = w.app.heap_url(&second_heap).await?;
    w.app
        .new_item(&w.session, &second_heap, json!({ "title": "Free" }))
        .await?;
    let linked = w
        .app
        .send(
            Method::PUT,
            &format!("{second_url}/jira"),
            Some(&w.session),
            Some(json!({ "epic_key": w.epic })),
        )
        .await?;

    let synced = w
        .app
        .send(Method::POST, &format!("{second_url}/jira/sync"), Some(&w.session), None)
        .await?;

    expect_that!(linked.status, eq(StatusCode::OK));
    expect_that!(synced.body, eq(&json!({ "pushed": 1, "failed": 0, "left": 51 })));
    expect_that!(
        w.children()?
            .iter()
            .map(|issue| issue.summary.as_str())
            .collect::<Vec<_>>(),
        elements_are![eq(&"Free")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_pass_that_ran_out_of_time_in_the_account_check_pushes_nothing_and_keeps_its_check() -> Result<()> {
    let w = world().await?;
    w.add_item("One", None).await?;
    w.add_item("Two", None).await?;
    w.link().await?;
    // The check takes longer than the pass may start Jira calls after the job began, and less than the budget.
    w.jira.answer_after(Duration::from_secs(9));

    let synced = w.sync().await?;
    let shown = w.app.send(Method::GET, "/api/v1/jira", Some(&w.session), None).await?;

    expect_that!(synced.status, eq(StatusCode::OK));
    expect_that!(synced.body, eq(&json!({ "pushed": 0, "failed": 0, "left": 2 })));
    expect_that!(w.children()?, is_empty());
    expect_that!(shown.body["check"]["status"], eq(&json!("ok")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_sync_the_client_gave_up_on_still_stores_the_issue_it_made() -> Result<()> {
    let w = world().await?;
    w.add_item("Once", None).await?;
    w.link().await?;
    w.jira.create_after(Duration::from_millis(600));

    let abandoned = tokio::time::timeout(Duration::from_millis(200), w.sync()).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    w.jira.create_after(Duration::ZERO);
    w.tick().await?;

    expect_that!(abandoned.is_err(), eq(true));
    expect_that!(w.jira.issue_count(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_issue_type_is_trimmed_and_checked() -> Result<()> {
    let w = world().await?;

    let blank = w.link_to(&w.epic, Some("   ")).await?;
    let long = w.link_to(&w.epic, Some(&"x".repeat(256))).await?;
    let padded = w.link_to(&w.epic, Some("  Bug  ")).await?;
    w.add_item("Typed", None).await?;
    w.link_to(&w.epic, Some("  Bug  ")).await?;
    w.tick().await?;

    expect_that!(blank.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(blank.body["field"], eq(&json!("issue_type")));
    expect_that!(long.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(long.body["field"], eq(&json!("issue_type")));
    expect_that!(padded.status, eq(StatusCode::OK));
    expect_that!(
        w.children()?.first().map(|issue| issue.issue_type.clone()),
        some(eq("Bug"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn linking_again_to_the_same_epic_writes_no_entry_and_retries_stopped_items() -> Result<()> {
    let w = world().await?;
    let (bad, issue) = bad_item(&w, "Bad").await?;
    w.jira.refuse_writes_to(&issue.key)?;
    w.edit_item(&bad, json!({ "title": "Worse" })).await?;
    for _ in 0..6 {
        w.tick().await?;
    }
    let stopped = w.jira.issue(&issue.key)?.refused;

    let again = w.link().await?;
    w.tick().await?;

    expect_that!(stopped, eq(5));
    expect_that!(again.status, eq(StatusCode::OK));
    expect_that!(w.jira.issue(&issue.key)?.refused, eq(6));
    let audit = w.app.audit_entries(&w.heap_id).await?;
    let links = audit.iter().filter(|(action, _)| action == "jira_linked").count();
    expect_that!(links, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_pass_that_only_dropped_rows_clears_the_links_stale_error() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Closed before it was made", None).await?;
    w.link().await?;
    let owner_id = me_id(&w).await?;
    let (other, _) = w.app.register("other@example.test").await?;
    let other_id = w.app.send(Method::GET, "/api/v1/me", Some(&other), None).await?.body["user"]["id"]
        .as_str()
        .context("no id")?
        .to_owned();
    w.app.add_member(&w.team_id, &other_id, Role::Admin).await?;
    w.app.set_member_role(&w.team_id, &owner_id, Role::Member).await?;
    w.tick().await?;
    let lost = w.heap().await?;
    w.app.set_member_role(&w.team_id, &owner_id, Role::Admin).await?;
    w.edit_item(&key, json!({ "state": "wont_do" })).await?;

    w.tick().await?;

    expect_that!(
        lost["jira_link"]["last_error"],
        eq(&json!("the owner lost access to the heap"))
    );
    expect_that!(w.heap().await?["jira_link"]["last_error"], eq(&Value::Null));
    expect_that!(w.jira.issue_count(), eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unlink_and_sync_on_an_unlinked_heap_say_it_is_not_linked() -> Result<()> {
    let w = world().await?;

    let unlink = w.unlink().await?;
    let sync = w.sync().await?;

    expect_that!(unlink.status, eq(StatusCode::NOT_FOUND));
    expect_that!(unlink.body["code"], eq(&json!("jira_not_linked")));
    expect_that!(sync.body["code"], eq(&json!("jira_not_linked")));
    Ok(())
}

/// A task with the fields the sync mirrors, made in the heap: need critical, an exact deadline, two tags (one with a
/// space), effort and impact, and steps (the first ticked, the second dropped, the third open).
async fn full_item(w: &World) -> Result<String> {
    let key = w.add_item("Full", Some("The context")).await?;
    let ops = w.app.new_tag_id(&w.session, &w.heap_id, "ops").await?;
    let review = w.app.new_tag_id(&w.session, &w.heap_id, "needs review").await?;
    w.edit_item(
        &key,
        json!({
            "kind": "task",
            "need": "critical",
            "effort": "m",
            "impact": "l",
            "due": { "date": "2027-03-12", "firm": true },
            "tag_ids": [ops, review],
        }),
    )
    .await?;
    for title in ["Ticked", "Dropped", "Open"] {
        w.add_step(&key, title).await?;
    }
    w.set_step(&key, 1, "ticked").await?;
    w.set_step(&key, 2, "dropped").await?;
    Ok(key)
}

#[gtest]
#[tokio::test]
async fn every_mapped_field_shows_on_the_issue_in_the_links_time_zone() -> Result<()> {
    let w = world().await?;
    let key = full_item(&w).await?;
    let loose = w.add_item("Loose", None).await?;
    w.edit_item(&loose, json!({ "due": { "date": "2027-03-15", "firm": false } }))
        .await?;
    let blocked = w.add_item("Blocked", None).await?;
    w.edit_item(
        &blocked,
        json!({ "state": "blocked", "blocked_reason": "Waits for the vendor" }),
    )
    .await?;
    let plain = w.add_item("Plain", None).await?;
    // Auckland is a day ahead of UTC when the exact deadline, the end of the day in Berlin, passes.
    w.link_with(json!({ "epic_key": w.epic }), "Pacific/Auckland").await?;

    w.tick().await?;

    let full = issue_of(&w, "Full")?;
    expect_that!(full.priority, some(eq("Highest")));
    expect_that!(full.duedate, some(eq("2027-03-13")));
    expect_that!(full.labels, unordered_elements_are![eq("ops"), eq("needs-review")]);
    let description = full.description.context("no description")?;
    let all = texts(&description);
    for wanted in [
        "The context",
        "Synced from Upheap",
        "Effort: M",
        "Impact: L",
        "Steps:",
        "\u{2611} Ticked",
        "Dropped",
        "\u{2610} Open",
        "Open in Upheap",
    ] {
        expect_that!(all, contains(eq(wanted)));
    }
    let types: Vec<&str> = description["content"]
        .as_array()
        .context("no content")?
        .iter()
        .filter_map(|block| block["type"].as_str())
        .collect();
    expect_that!(
        types,
        elements_are![
            eq(&"paragraph"),
            eq(&"rule"),
            eq(&"heading"),
            eq(&"bulletList"),
            eq(&"paragraph")
        ]
    );
    let json = description.to_string();
    expect_that!(json.as_str(), contains_substring(format!("/{key}\"")));
    expect_that!(json.as_str(), contains_substring("/h/"));
    expect_that!(json.as_str(), contains_substring("\"strike\""));
    expect_that!(json.as_str(), not(contains_substring("Due:")));
    let loose_texts = texts_of(&issue_of(&w, "Loose")?)?;
    expect_that!(loose_texts, contains(eq("Due: around 16 Mar 2027")));
    expect_that!(issue_of(&w, "Loose")?.duedate, none());
    expect_that!(issue_of(&w, "Loose")?.priority, some(eq("Medium")));
    expect_that!(
        texts_of(&issue_of(&w, "Blocked")?)?,
        contains(eq("Blocked: Waits for the vendor"))
    );
    let plain_description = issue_of(&w, "Plain")?.description.context("no description")?;
    expect_that!(
        texts(&plain_description),
        elements_are![eq("Synced from Upheap"), eq("Open in Upheap")]
    );
    expect_that!(plain_description["content"][0], eq(&json!({ "type": "rule" })));
    expect_that!(issue_of(&w, "Plain")?.labels, is_empty());
    let _ = plain;
    Ok(())
}

fn texts_of(issue: &common::fake_jira::FakeIssue) -> Result<Vec<String>> {
    Ok(texts(issue.description.as_ref().context("no description")?))
}

#[gtest]
#[tokio::test]
async fn a_changed_step_makes_one_edit_with_a_new_description_and_no_change_makes_none() -> Result<()> {
    let w = world().await?;
    let key = full_item(&w).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Full")?.key;
    let writes = w.jira.writes();

    w.tick().await?;
    let unchanged = w.jira.writes();
    w.set_step(&key, 3, "ticked").await?;
    w.tick().await?;

    expect_that!(unchanged, eq(writes));
    let issue = w.jira.issue(&issue_key)?;
    expect_that!(issue.edits, eq(&vec![vec!["description".to_owned()]]));
    expect_that!(w.jira.writes(), eq(writes + 1));
    expect_that!(texts_of(&issue)?, contains(eq("\u{2611} Open")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_priority_map_overrides_a_default() -> Result<()> {
    let w = world().await?;
    w.add_item("Expected", None).await?;
    let idea = w.add_item("Idea", None).await?;
    w.edit_item(&idea, json!({ "need": "idea" })).await?;

    let linked = w
        .link_with(
            json!({ "epic_key": w.epic, "priority_map": { "expected": "High" } }),
            "Europe/Berlin",
        )
        .await?;
    w.tick().await?;

    expect_that!(linked.status, eq(StatusCode::OK));
    expect_that!(issue_of(&w, "Expected")?.priority, some(eq("High")));
    expect_that!(issue_of(&w, "Idea")?.priority, some(eq("Lowest")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unknown_need_in_the_priority_map_is_refused() -> Result<()> {
    let w = world().await?;

    let linked = w
        .link_with(
            json!({ "epic_key": w.epic, "priority_map": { "urgent": "High" } }),
            "Europe/Berlin",
        )
        .await?;

    expect_that!(linked.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(w.heap().await?["jira_link"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_field_the_screen_lacks_is_skipped_and_shown_on_the_link() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Screen", None).await?;
    w.edit_item(
        &key,
        json!({ "need": "critical", "due": { "date": "2027-03-12", "firm": true } }),
    )
    .await?;
    w.jira.refuse_fields(&["priority"]);
    w.link().await?;

    w.tick().await?;

    let issue = issue_of(&w, "Screen")?;
    expect_that!(issue.priority, none());
    expect_that!(issue.duedate, some(eq("2027-03-12")));
    let heap = w.heap().await?;
    let error = heap["jira_link"]["last_error"].as_str().context("no error")?.to_owned();
    expect_that!(
        error.as_str(),
        starts_with(format!("{}: Jira won't take priority: ", issue.key))
    );
    expect_that!(error.as_str(), contains_substring("cannot be set"));
    // A note, not a failure: the pass still counts as one that pushed.
    expect_that!(heap["jira_link"]["last_pass_at"], not(eq(&Value::Null)));
    // The row is gone, and the item isn't tried again.
    let writes = w.jira.writes();
    w.tick().await?;
    expect_that!(w.jira.writes(), eq(writes));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_skipped_field_does_not_hide_another_items_failure() -> Result<()> {
    let w = world().await?;
    let bad = w.add_item("Bad", None).await?;
    let screen = w.add_item("Screen", None).await?;
    w.link().await?;
    w.tick().await?;
    let bad_issue = issue_of(&w, "Bad")?;
    w.jira.refuse_writes_to(&bad_issue.key)?;
    w.jira.refuse_fields(&["priority"]);

    w.edit_item(&bad, json!({ "title": "Worse" })).await?;
    w.edit_item(&screen, json!({ "need": "critical" })).await?;
    w.tick().await?;

    let heap = w.heap().await?;
    let error = heap["jira_link"]["last_error"].as_str().context("no error")?;
    expect_that!(error, starts_with(format!("{}: ", bad_issue.key)));
    expect_that!(error, contains_substring("The fake refuses this issue's writes"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_edit_refused_for_a_field_is_sent_again_without_it() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Screen", None).await?;
    w.link().await?;
    w.tick().await?;
    w.jira.refuse_fields(&["priority", "labels"]);

    w.edit_item(&key, json!({ "need": "critical", "title": "Screen two" }))
        .await?;
    w.tick().await?;

    let issue = issue_of(&w, "Screen two")?;
    expect_that!(issue.priority, some(eq("Medium")));
    let heap = w.heap().await?;
    let error = heap["jira_link"]["last_error"].as_str().context("no error")?;
    expect_that!(error, contains_substring("Jira won't take priority: "));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn clearing_the_deadline_clears_the_due_date_and_removing_a_tag_removes_the_label() -> Result<()> {
    let w = world().await?;
    let key = full_item(&w).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Full")?.key;
    let ops = w.app.new_tag_id(&w.session, &w.heap_id, "extra").await?;

    w.edit_item(&key, json!({ "due": null, "tag_ids": [ops] })).await?;
    w.tick().await?;

    let issue = w.jira.issue(&issue_key)?;
    expect_that!(issue.duedate, none());
    expect_that!(issue.labels, elements_are![eq("extra")]);
    Ok(())
}

/// Sends `body` as a `PATCH` to the tag at `path` (as the API returned it), and answers the tag as saved.
async fn edit_tag(w: &World, path: &str, tag: &Value, body: Value) -> Result<Value> {
    let saved = w.app.patch(&w.session, path, &tag["version"], body).await?;
    anyhow::ensure!(saved.status == StatusCode::OK, "tag edit failed: {}", saved.body);
    Ok(saved.body)
}

#[gtest]
#[tokio::test]
async fn renaming_a_heap_tag_relabels_its_items_issues_on_the_next_tick_and_a_colour_change_marks_nothing() -> Result<()>
{
    let w = world().await?;
    full_item(&w).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Full")?.key;
    let tags = w
        .app
        .send(Method::GET, &format!("{}/tags", w.heap_url), Some(&w.session), None)
        .await?;
    let ops = tags.body["tags"]
        .as_array()
        .context("no tags")?
        .iter()
        .find(|tag| tag["name"] == "ops")
        .context("no ops tag")?
        .clone();
    let path = format!("{}/tags/{}", w.heap_url, ops["id"].as_str().context("tag has no id")?);

    let renamed = edit_tag(&w, &path, &ops, json!({ "name": "platform team" })).await?;
    w.tick().await?;

    expect_that!(
        w.jira.issue(&issue_key)?.labels,
        unordered_elements_are![eq("platform-team"), eq("needs-review")]
    );

    edit_tag(
        &w,
        &path,
        &renamed,
        json!({ "color": "rose", "description": "Runs it" }),
    )
    .await?;
    // The push writes only what differs, so only its counts show whether the item was marked.
    let synced = w.sync().await?;

    expect_that!(synced.body, eq(&json!({ "pushed": 0, "failed": 0, "left": 0 })));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn renaming_a_team_tag_relabels_its_items_issues_on_the_next_tick() -> Result<()> {
    let w = world().await?;
    let team_url = w.app.team_url(&w.team_id).await?;
    let made = w
        .app
        .send(
            Method::POST,
            &format!("{team_url}/tags"),
            Some(&w.session),
            Some(json!({ "name": "ops" })),
        )
        .await?;
    anyhow::ensure!(made.status == StatusCode::CREATED, "team tag failed: {}", made.body);
    let tag = made.body;
    let key = w.add_item("Tagged", None).await?;
    w.edit_item(&key, json!({ "tag_ids": [tag["id"]] })).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Tagged")?.key;
    expect_that!(w.jira.issue(&issue_key)?.labels, elements_are![eq("ops")]);

    let path = format!("{team_url}/tags/{}", tag["id"].as_str().context("tag has no id")?);
    edit_tag(&w, &path, &tag, json!({ "name": "Platform" })).await?;
    w.tick().await?;

    expect_that!(w.jira.issue(&issue_key)?.labels, elements_are![eq("Platform")]);
    Ok(())
}

/// Sends `body` as a `PATCH` to the resource at `path`, at its current version, and answers it as saved.
async fn patch_current(w: &World, path: &str, body: Value) -> Result<Value> {
    let current = w.app.send(Method::GET, path, Some(&w.session), None).await?;
    let saved = w.app.patch(&w.session, path, &current.body["version"], body).await?;
    anyhow::ensure!(saved.status == StatusCode::OK, "edit failed: {}", saved.body);
    Ok(saved.body)
}

#[gtest]
#[tokio::test]
async fn a_heap_slug_change_brings_its_issues_links_up_to_date_on_the_next_tick_and_a_name_change_writes_nothing()
-> Result<()> {
    let w = world().await?;
    let open = w.add_item("Open", None).await?;
    let closed = w.add_item("Closed", None).await?;
    w.link().await?;
    w.tick().await?;
    w.edit_item(&closed, json!({ "state": "wont_do" })).await?;
    w.tick().await?;
    let team = w
        .app
        .send(Method::GET, &w.app.team_url(&w.team_id).await?, Some(&w.session), None)
        .await?;
    let team_slug = team.body["slug"].as_str().context("team has no slug")?.to_owned();

    patch_current(&w, &w.heap_url, json!({ "slug": "renamed" })).await?;
    w.tick().await?;

    for (title, key) in [("Open", &open), ("Closed", &closed)] {
        let description = issue_of(&w, title)?.description.context("no description")?.to_string();
        expect_that!(
            description,
            contains_substring(format!("/h/{team_slug}/renamed/{key}\""))
        );
    }

    let writes = w.jira.writes();
    patch_current(
        &w,
        &w.app.heap_url(&w.heap_id).await?,
        json!({ "name": "Another name" }),
    )
    .await?;
    w.tick().await?;

    expect_that!(w.jira.writes(), eq(writes));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_slug_changes_backlog_bigger_than_one_pass_does_not_hold_up_an_ordinary_edit() -> Result<()> {
    let w = world().await?;
    // One more than a pass takes, so the backlog needs two passes.
    let mut keys = Vec::new();
    for number in 0..51 {
        keys.push(w.add_item(&format!("Item {number}"), None).await?);
    }
    w.link().await?;
    for _ in 0..2 {
        w.tick().await?;
    }
    expect_that!(w.children()?.len(), eq(51));
    let with_new_link = |w: &World| -> Result<usize> {
        Ok(w.children()?
            .into_iter()
            .filter(|issue| {
                issue
                    .description
                    .as_ref()
                    .is_some_and(|d| d.to_string().contains("/renamed/"))
            })
            .count())
    };

    patch_current(&w, &w.heap_url, json!({ "slug": "renamed" })).await?;
    let path = format!("{}/items/{}", w.app.heap_url(&w.heap_id).await?, keys[50]);
    let item = w.app.send(Method::GET, &path, Some(&w.session), None).await?;
    let saved = w
        .app
        .patch(&w.session, &path, &item.body["version"], json!({ "title": "Edited" }))
        .await?;
    expect_that!(saved.status, eq(StatusCode::OK));
    w.tick().await?;

    let edited = issue_of(&w, "Edited")?;
    expect_that!(
        edited.description.context("no description")?.to_string(),
        contains_substring("/renamed/")
    );
    expect_that!(with_new_link(&w)?, lt(51));

    w.tick().await?;

    expect_that!(with_new_link(&w)?, eq(51));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_team_slug_change_brings_its_linked_heaps_issues_links_up_to_date_on_the_next_tick() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Open", None).await?;
    w.link().await?;
    w.tick().await?;
    let heap_slug = w.heap().await?["slug"].as_str().context("heap has no slug")?.to_owned();

    patch_current(&w, &w.app.team_url(&w.team_id).await?, json!({ "slug": "crew" })).await?;
    w.tick().await?;

    let description = issue_of(&w, "Open")?.description.context("no description")?.to_string();
    expect_that!(description, contains_substring(format!("/h/crew/{heap_slug}/{key}\"")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_label_added_in_jira_is_removed_on_the_items_next_push() -> Result<()> {
    let w = world().await?;
    let key = w.add_item("Labelled", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Labelled")?.key;
    w.jira.add_label(&issue_key, "from-jira")?;

    w.edit_item(&key, json!({ "title": "Labelled again" })).await?;
    w.tick().await?;

    expect_that!(w.jira.issue(&issue_key)?.labels, is_empty());
    Ok(())
}

impl World {
    async fn comment(&self, key: &str, body: &str) -> Result<()> {
        let added = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/comments", self.heap_url),
                Some(&self.session),
                Some(json!({ "body": body })),
            )
            .await?;
        anyhow::ensure!(added.status == StatusCode::CREATED, "comment failed: {}", added.body);
        Ok(())
    }

    async fn item(&self, key: &str) -> Result<Value> {
        let path = format!("{}/items/{key}", self.heap_url);
        Ok(self.app.send(Method::GET, &path, Some(&self.session), None).await?.body)
    }
}

/// The Markdown of each comment on `issue`, oldest first.
fn jira_comments(w: &World, key: &str) -> Result<Vec<String>> {
    Ok(w.jira.issue(key)?.comments.iter().map(|c| c.markdown()).collect())
}

#[gtest]
#[tokio::test]
async fn comments_go_both_ways_once_and_do_not_echo() -> Result<()> {
    // Arrange: a comment written before the heap is linked.
    let w = world().await?;
    let key = w.add_item("Commented", None).await?;
    w.comment(&key, "Before the link").await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Commented")?.key;
    w.jira
        .add_comment_by(&issue_key, "Colleague Jay", "Looks **good** to me")?;

    // Act
    w.tick().await?;
    w.tick().await?;

    // Assert
    expect_that!(
        jira_comments(&w, &issue_key)?,
        elements_are![
            eq("**From Upheap, Tester**\n\nBefore the link"),
            eq("Looks **good** to me")
        ]
    );
    let item = w.item(&key).await?;
    let comments: Vec<String> = item["comments"]
        .as_array()
        .context("no comments")?
        .iter()
        .filter_map(|comment| comment["body"].as_str().map(str::to_owned))
        .collect();
    expect_that!(
        comments,
        elements_are![
            eq("Before the link"),
            eq(&format!(
                "**From Jira, Colleague Jay** ({issue_key}):\n\nLooks **good** to me"
            ))
        ]
    );
    let item_id = item["id"].as_str().context("no id")?;
    let history = w
        .app
        .send(
            Method::GET,
            &format!("{}/audit?entity_id={item_id}", w.heap_url),
            Some(&w.session),
            None,
        )
        .await?;
    let added: Vec<&Value> = history.body["entries"]
        .as_array()
        .context("no entries")?
        .iter()
        .filter(|entry| entry["action"] == json!("comment_added"))
        .collect();
    expect_that!(added.len(), eq(2));
    expect_that!(added[0]["source"], eq(&json!("jira")));
    expect_that!(added[1]["source"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_comment_written_in_a_run_says_whose_agent_wrote_it() -> Result<()> {
    // Arrange: the owner sends the item to their agent, whose run comments.
    let w = world().await?;
    let key = w.add_item("Agent work", Some("Why")).await?;
    w.app.accept_heap(&w.session, &w.heap_id).await?;
    let sent = w
        .app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.heap_url),
            Some(&w.session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let heap_ref = w
        .heap_url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = w
        .app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&w.session),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    let run = claimed.body["run"]["id"].as_str().context("no run")?.to_owned();
    let by_agent = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/items/{key}/comments", w.heap_url),
            Some(&w.session),
            Some(json!({ "body": "Wrote the context." })),
            &[common::CSRF, ("upheap-run", &run)],
        )
        .await?;
    anyhow::ensure!(
        by_agent.status == StatusCode::CREATED,
        "comment failed: {}",
        by_agent.body
    );
    w.link().await?;

    // Act
    w.tick().await?;

    // Assert
    let issue_key = issue_of(&w, "Agent work")?.key;
    expect_that!(
        jira_comments(&w, &issue_key)?,
        elements_are![eq("**From Upheap, Tester's agent**\n\nWrote the context.")]
    );
    Ok(())
}

/// Ada joins the owner's team, adds an item and sends it to her agent, which claims it. Her session and the item's key.
async fn item_held_for_ada(w: &World, title: &str) -> Result<(String, String)> {
    let (ada, _) = w.app.register_as("ada@example.test", "Ada").await?;
    let me = w.app.send(Method::GET, "/api/v1/me", Some(&ada), None).await?;
    let ada_id = me.body["user"]["id"].as_str().context("no id")?.to_owned();
    w.app.add_member(&w.team_id, &ada_id, Role::Member).await?;
    w.app.accept_heap(&ada, &w.heap_id).await?;
    let item = w
        .app
        .new_item(&ada, &w.heap_id, json!({ "title": title, "description": "Why" }))
        .await?;
    let key = item["key"].as_str().context("no key")?.to_owned();
    let sent = w
        .app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.heap_url),
            Some(&ada),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let heap_ref = w
        .heap_url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = w
        .app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&ada),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    Ok((ada, key))
}

#[gtest]
#[tokio::test]
async fn a_jira_comment_on_a_held_item_waits_for_the_agents_turn_to_end() -> Result<()> {
    // Arrange: Ada's agent holds her item on the owner's team heap.
    let w = world().await?;
    let (ada, key) = item_held_for_ada(&w, "Held").await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Held")?.key;
    w.jira.add_comment_by(&issue_key, "Colleague Jay", "A question")?;

    // Act
    w.tick().await?;
    let while_held = w.item(&key).await?["comments"].clone();
    let taken = w
        .app
        .send(
            Method::DELETE,
            &format!("{}/items/{key}/turn", w.heap_url),
            Some(&ada),
            None,
        )
        .await?;
    anyhow::ensure!(taken.status == StatusCode::OK, "take back failed: {}", taken.body);
    w.tick().await?;
    w.tick().await?;

    // Assert
    expect_that!(while_held, eq(&json!([])));
    let after = w.item(&key).await?;
    let comments = after["comments"].as_array().context("no comments")?;
    expect_that!(comments.len(), eq(1));
    expect_that!(
        comments[0]["body"],
        eq(&json!(format!(
            "**From Jira, Colleague Jay** ({issue_key}):\n\nA question"
        )))
    );
    Ok(())
}

/// How the window of the last search reads: `-<N>m`.
fn window_of(w: &World) -> Result<String> {
    let jql = w.jira.last_search().context("no search")?;
    let from = jql.find("\"-").context("no window")? + 1;
    let rest = &jql[from..];
    Ok(rest[..rest.find('"').context("no end")?].to_owned())
}

/// `at` and `minutes` minutes.
fn later(at: domain::Timestamp, minutes: i64) -> domain::Timestamp {
    at.checked_add(domain::Duration::from_minutes(minutes)).unwrap_or(at)
}

/// Jira's `updated` for `at`.
fn jira_time(at: domain::Timestamp) -> String {
    chrono::DateTime::from_timestamp_millis(at.as_millis())
        .map(|time| time.format("%Y-%m-%dT%H:%M:%S%.3f+0000").to_string())
        .unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn a_held_comment_does_not_stop_the_poll_time() -> Result<()> {
    // Arrange: the owner's item and Ada's held one, both with new Jira comments; the held item's issue was
    // updated last.
    let w = world().await?;
    let (_ada, held_key) = item_held_for_ada(&w, "Held").await?;
    let own_key = w.add_item("Own", None).await?;
    w.link().await?;
    w.tick().await?;
    let started = w.app.clock.now();
    let own_issue = issue_of(&w, "Own")?.key;
    let held_issue = issue_of(&w, "Held")?.key;
    w.jira.add_comment_by(&own_issue, "Colleague Jay", "First")?;
    w.jira.add_comment_by(&held_issue, "Colleague Jay", "Second")?;
    w.app.clock.advance(domain::Duration::from_minutes(10));
    w.jira.set_updated(&own_issue, &jira_time(later(started, 2)))?;
    w.jira.set_updated(&held_issue, &jira_time(later(started, 4)))?;

    // Act: a tick with the second comment waiting, then another 20 minutes on.
    w.tick().await?;
    w.app.clock.advance(domain::Duration::from_minutes(20));
    w.tick().await?;

    // Assert: the first comment came and the second waits. Both issues were read in one search, so the poll time
    // moved to its start and the window reaches back only the 20 minutes since, plus the overlap.
    expect_that!(
        w.item(&own_key).await?["comments"].as_array().map(Vec::len),
        some(eq(1))
    );
    expect_that!(
        w.item(&held_key).await?["comments"].as_array().map(Vec::len),
        some(eq(0))
    );
    expect_that!(window_of(&w)?, eq("-25m"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn issues_updated_after_a_held_one_arrive_across_ticks_while_the_hold_lasts() -> Result<()> {
    // Arrange: Ada's held item and three of the owner's, whose issues were updated after it, one after the other.
    // Reading the comments of the two slow ones takes longer than a poll's budget, so the last one is cut off.
    let w = world().await?;
    let (ada, held_key) = item_held_for_ada(&w, "Held").await?;
    w.add_item("First slow", None).await?;
    w.add_item("Second slow", None).await?;
    let last_key = w.add_item("Last", None).await?;
    w.link().await?;
    w.tick().await?;
    w.jira.honour_windows(w.app.clock.clone());
    let t = w.app.clock.now();
    let held_issue = issue_of(&w, "Held")?.key;
    let slow_issues = [issue_of(&w, "First slow")?.key, issue_of(&w, "Second slow")?.key];
    let last_issue = issue_of(&w, "Last")?.key;
    w.jira.add_comment_by(&held_issue, "Colleague Jay", "Waits")?;
    w.jira.set_updated(&held_issue, &jira_time(later(t, 1)))?;
    for (minutes, issue) in [10, 20].into_iter().zip(&slow_issues) {
        w.jira.add_comment_by(issue, "Colleague Jay", "Late")?;
        w.jira.set_updated(issue, &jira_time(later(t, minutes)))?;
        // Under the client's 10 s timeout, and the two together past the 14 s budget for starting a call; the second
        // still ends before the 18 s cut-off of a call already running, with about 3 s to spare for the tick's work.
        w.jira.comments_after(issue, Duration::from_millis(7_500))?;
    }
    w.jira.add_comment_by(&last_issue, "Colleague Jay", "Late")?;
    w.jira.set_updated(&last_issue, &jira_time(later(t, 30)))?;
    w.app.clock.advance(domain::Duration::from_minutes(40));

    // Act: the first tick reads the held issue and both slow ones, and runs out of time before the last; the second
    // starts its search from the second slow issue, not from the held one.
    w.tick().await?;
    w.app.clock.advance(domain::Duration::from_minutes(1));
    w.tick().await?;

    // Assert
    expect_that!(
        w.item(&last_key).await?["comments"].as_array().map(Vec::len),
        some(eq(1))
    );
    expect_that!(
        w.item(&held_key).await?["comments"].as_array().map(Vec::len),
        some(eq(0))
    );

    // Act: Ada's turn is taken back.
    let taken = w
        .app
        .send(
            Method::DELETE,
            &format!("{}/items/{held_key}/turn", w.heap_url),
            Some(&ada),
            None,
        )
        .await?;
    anyhow::ensure!(taken.status == StatusCode::OK, "take back failed: {}", taken.body);
    w.tick().await?;

    // Assert
    expect_that!(
        w.item(&held_key).await?["comments"].as_array().map(Vec::len),
        some(eq(1))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_link_held_on_a_waiting_comment_does_not_starve_another_link() -> Result<()> {
    // Arrange: the first heap's link waits on Ada's held item, and reading the comments of its two other issues takes
    // longer than the poll's 14 s; a second heap, linked later to another epic, has a new Jira comment.
    let w = world().await?;
    let (_ada, held_key) = item_held_for_ada(&w, "Held").await?;
    w.add_item("First slow", None).await?;
    w.add_item("Second slow", None).await?;
    w.link().await?;
    w.app.clock.advance(domain::Duration::from_minutes(1));
    let (_, second_heap) = w.app.shared_heap(&w.session).await?;
    let second_url = w.app.heap_url(&second_heap).await?;
    let free = w
        .app
        .new_item(&w.session, &second_heap, json!({ "title": "Free" }))
        .await?;
    let free_key = free["key"].as_str().context("no key")?.to_owned();
    let second_epic = w.jira.add_epic("The second epic");
    let linked = w
        .app
        .send(
            Method::PUT,
            &format!("{second_url}/jira"),
            Some(&w.session),
            Some(json!({ "epic_key": second_epic })),
        )
        .await?;
    anyhow::ensure!(linked.status == StatusCode::OK, "link failed: {}", linked.body);
    w.tick().await?;
    let started = w.app.clock.now();
    let held_issue = issue_of(&w, "Held")?.key;
    let slow_issues = [issue_of(&w, "First slow")?.key, issue_of(&w, "Second slow")?.key];
    let free_issue = w
        .jira
        .children_of(&second_epic)?
        .first()
        .context("no issue for the second heap")?
        .key
        .clone();
    w.jira.add_comment_by(&held_issue, "Colleague Jay", "Waits")?;
    w.jira.set_updated(&held_issue, &jira_time(later(started, 1)))?;
    for (n, issue) in (2..).zip(&slow_issues) {
        w.jira.set_updated(issue, &jira_time(later(started, n)))?;
        // Under the client's 10 s timeout, and the two together past the budget.
        w.jira.comments_after(issue, Duration::from_millis(7_500))?;
    }
    w.jira.add_comment_by(&free_issue, "Colleague Jay", "Hello")?;
    w.app.clock.advance(domain::Duration::from_minutes(5));

    // Act: the first tick spends its budget on the first link (the setup tick tried both at the same time, and the
    // tie goes to the older heap); the second starts with the link not tried since.
    let free_path = format!("{second_url}/items/{free_key}");
    w.tick().await?;
    let after_first = w.app.send(Method::GET, &free_path, Some(&w.session), None).await?;
    w.tick().await?;
    let after_second = w.app.send(Method::GET, &free_path, Some(&w.session), None).await?;

    // Assert
    expect_that!(after_first.body["comments"].as_array().map(Vec::len), some(eq(0)));
    expect_that!(after_second.body["comments"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(
        w.item(&held_key).await?["comments"].as_array().map(Vec::len),
        some(eq(0))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_jira_comment_on_an_issue_whose_item_moved_to_another_heap_is_skipped() -> Result<()> {
    // Arrange: a synced item, then moved to another heap.
    let w = world().await?;
    let key = w.add_item("Moving", None).await?;
    w.link().await?;
    w.tick().await?;
    let (_team, other) = w.app.shared_heap(&w.session).await?;
    let item = w.item(&key).await?;
    let moved = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/items/{key}/move", w.heap_url),
            Some(&w.session),
            Some(json!({ "heap_id": other })),
            &[common::CSRF, ("if-match", &item["version"].to_string())],
        )
        .await?;
    anyhow::ensure!(moved.status == StatusCode::OK, "move failed: {}", moved.body);
    let issue_key = issue_of(&w, "Moving")?.key;
    w.jira.add_comment_by(&issue_key, "Colleague Jay", "Too late")?;

    // Act
    w.tick().await?;

    // Assert
    let now_in = w.app.heap_url(&other).await?;
    let read = w
        .app
        .send(Method::GET, &format!("{now_in}/items/{key}"), Some(&w.session), None)
        .await?;
    expect_that!(read.body["comments"], eq(&json!([])));
    Ok(())
}

/// Moves the item `key`, now in the heap `from`, to the heap `to`.
async fn move_to(w: &World, key: &str, from: &str, to: &str) -> Result<()> {
    let from_url = w.app.heap_url(from).await?;
    let path = format!("{from_url}/items/{key}");
    let item = w.app.send(Method::GET, &path, Some(&w.session), None).await?;
    let moved = w
        .app
        .send_with(
            Method::POST,
            &format!("{path}/move"),
            Some(&w.session),
            Some(json!({ "heap_id": to })),
            &[common::CSRF, ("if-match", &item.body["version"].to_string())],
        )
        .await?;
    anyhow::ensure!(moved.status == StatusCode::OK, "move failed: {}", moved.body);
    Ok(())
}

const MOVED_OUT: &str = "Moved out of the synced heap in Upheap";

#[gtest]
#[tokio::test]
async fn an_item_moved_to_an_unlinked_heap_gets_one_last_comment_and_stops_syncing() -> Result<()> {
    // Arrange: a synced item, and two heaps of the team that aren't linked.
    let w = world().await?;
    let key = w.add_item("Leaving", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Leaving")?.key;
    let unlinked = w.app.child_heap(&w.session, &w.heap_id, "Unlinked").await?;
    let third = w.app.child_heap(&w.session, &w.heap_id, "Third").await?;

    // Act
    move_to(&w, &key, &w.heap_id, &unlinked).await?;
    w.tick().await?;

    // Assert
    expect_that!(jira_comments(&w, &issue_key)?, elements_are![eq(MOVED_OUT)]);
    expect_that!(w.jira.issue(&issue_key)?.edits.len(), eq(0));

    // Act: it is edited and moved again, in heaps that aren't linked.
    let writes = w.jira.writes();
    let url = w.app.heap_url(&unlinked).await?;
    let path = format!("{url}/items/{key}");
    let item = w.app.send(Method::GET, &path, Some(&w.session), None).await?;
    let edited = w
        .app
        .patch(&w.session, &path, &item.body["version"], json!({ "title": "Gone" }))
        .await?;
    anyhow::ensure!(edited.status == StatusCode::OK, "edit failed: {}", edited.body);
    move_to(&w, &key, &unlinked, &third).await?;
    w.tick().await?;

    // Assert
    expect_that!(jira_comments(&w, &issue_key)?, elements_are![eq(MOVED_OUT)]);
    expect_that!(w.jira.writes(), eq(writes));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_moved_to_a_heap_linked_to_another_epic_moves_under_that_epic_without_a_comment() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.add_item("Reparented", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue = issue_of(&w, "Reparented")?;
    let second_epic = w.jira.add_epic("The second epic");
    let second = w.app.child_heap(&w.session, &w.heap_id, "Second").await?;
    let linked = w
        .app
        .send(
            Method::PUT,
            &format!("{}/jira", w.app.heap_url(&second).await?),
            Some(&w.session),
            Some(json!({ "epic_key": second_epic })),
        )
        .await?;
    anyhow::ensure!(linked.status == StatusCode::OK, "link failed: {}", linked.body);

    // Act
    move_to(&w, &key, &w.heap_id, &second).await?;
    w.tick().await?;

    // Assert
    let after = w.jira.issue(&issue.key)?;
    expect_that!(after.comments, is_empty());
    expect_that!(after.parent, some(eq(&w.jira.id_of(&second_epic)?)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn editing_an_item_of_an_unlinked_heap_adds_no_comment() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.add_item("Left behind", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Left behind")?.key;
    w.unlink().await?;

    // Act
    w.edit_item(&key, json!({ "title": "Edited after unlinking" })).await?;
    w.tick().await?;

    // Assert
    expect_that!(jira_comments(&w, &issue_key)?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_moved_back_into_the_linked_heap_syncs_the_same_issue_and_comments_again_on_the_next_move_out()
-> Result<()> {
    // Arrange: an item that left, and its comment.
    let w = world().await?;
    let key = w.add_item("Back and forth", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Back and forth")?.key;
    let unlinked = w.app.child_heap(&w.session, &w.heap_id, "Unlinked").await?;
    move_to(&w, &key, &w.heap_id, &unlinked).await?;
    w.tick().await?;
    expect_that!(jira_comments(&w, &issue_key)?.len(), eq(1));

    // Act: back in, edited.
    move_to(&w, &key, &unlinked, &w.heap_id).await?;
    w.edit_item(&key, json!({ "title": "Back again" })).await?;
    w.tick().await?;

    // Assert
    let issue = w.jira.issue(&issue_key)?;
    expect_that!(issue.summary, eq("Back again"));
    expect_that!(w.jira.issue_count(), eq(1));
    expect_that!(jira_comments(&w, &issue_key)?.len(), eq(1));

    // Act: out again.
    move_to(&w, &key, &w.heap_id, &unlinked).await?;
    w.tick().await?;

    // Assert
    expect_that!(
        jira_comments(&w, &issue_key)?,
        elements_are![eq(MOVED_OUT), eq(MOVED_OUT)]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_moved_out_and_back_before_a_tick_gets_no_comment() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.add_item("Round trip", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Round trip")?.key;
    let unlinked = w.app.child_heap(&w.session, &w.heap_id, "Unlinked").await?;

    // Act
    move_to(&w, &key, &w.heap_id, &unlinked).await?;
    move_to(&w, &key, &unlinked, &w.heap_id).await?;
    w.tick().await?;

    // Assert
    expect_that!(jira_comments(&w, &issue_key)?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_failed_last_comment_is_recorded_on_the_old_heaps_link() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.add_item("Deleted", None).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Deleted")?.key;
    let unlinked = w.app.child_heap(&w.session, &w.heap_id, "Unlinked").await?;
    move_to(&w, &key, &w.heap_id, &unlinked).await?;
    w.jira.delete_issue(&issue_key)?;

    // Act
    w.tick().await?;

    // Assert
    let error = w.heap().await?["jira_link"]["last_error"].clone();
    expect_that!(error.as_str(), some(contains_substring(issue_key.as_str())));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_jira_comment_on_a_full_item_is_skipped_and_noted_on_the_link() -> Result<()> {
    // Arrange: an item with the most comments it can take, all sent to Jira.
    let w = world().await?;
    let key = w.add_item("Busy", None).await?;
    w.link().await?;
    w.tick().await?;
    for number in 0..domain::comment::MAX_COMMENTS {
        w.comment(&key, &format!("Comment {number}")).await?;
    }
    let issue_key = issue_of(&w, "Busy")?.key;
    w.jira.add_comment_by(&issue_key, "Colleague Jay", "One too many")?;

    // Act
    w.tick().await?;
    w.tick().await?;

    // Assert
    let item = w.item(&key).await?;
    expect_that!(
        item["comments"].as_array().map(Vec::len),
        some(eq(domain::comment::MAX_COMMENTS))
    );
    let error = w.heap().await?["jira_link"]["last_error"].clone();
    expect_that!(
        error.as_str().unwrap_or_default(),
        contains_substring("the item has the most comments it can take")
    );
    Ok(())
}

/// How many edits of the issue `key` set its description.
fn description_edits(w: &World, key: &str) -> Result<usize> {
    Ok(w.jira
        .issue(key)?
        .edits
        .iter()
        .filter(|fields| fields.iter().any(|field| field == "description"))
        .count())
}

/// The audit entries of the item `key` with `action`.
async fn entries(w: &World, key: &str, action: &str) -> Result<Vec<Value>> {
    let item_id = w.item(key).await?["id"].as_str().context("no id")?.to_owned();
    let history = w
        .app
        .send(
            Method::GET,
            &format!("{}/audit?entity_id={item_id}", w.heap_url),
            Some(&w.session),
            None,
        )
        .await?;
    Ok(history.body["entries"]
        .as_array()
        .context("no entries")?
        .iter()
        .filter(|entry| entry["action"] == json!(action))
        .cloned()
        .collect())
}

fn description_markdown(w: &World, key: &str) -> Result<String> {
    let issue = w.jira.issue(key)?;
    Ok(issue
        .description
        .as_ref()
        .map(jira::adf_to_markdown)
        .unwrap_or_default())
}

#[gtest]
#[tokio::test]
async fn a_description_edited_in_jira_replaces_the_context_when_it_did_not_change_here() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.add_item("Edited", Some("Original")).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Edited")?.key;
    let before = description_markdown(&w, &issue_key)?;
    w.jira
        .edit_description_by_colleague(&issue_key, &before.replace("Original", "Edited in **Jira**"))?;

    // Act
    for _ in 0..3 {
        w.tick().await?;
    }

    // Assert
    expect_that!(w.item(&key).await?["description"], eq(&json!("Edited in **Jira**")));
    let updated = entries(&w, &key, "item_updated").await?;
    let from_jira: Vec<&Value> = updated
        .iter()
        .filter(|entry| entry["source"] == json!("jira"))
        .collect();
    expect_that!(from_jira.len(), eq(1));
    expect_that!(from_jira[0]["actor"]["id"], eq(&json!(me_id(&w).await?)));
    expect_that!(description_edits(&w, &issue_key)?, eq(1));
    expect_that!(
        description_markdown(&w, &issue_key)?,
        starts_with("Edited in **Jira**\n\n---\n\n## Synced from Upheap")
    );
    let writes = w.jira.writes();
    w.tick().await?;
    expect_that!(w.jira.writes(), eq(writes));
    expect_that!(description_edits(&w, &issue_key)?, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_description_edited_in_jira_and_the_context_changed_here_keeps_the_context_and_posts_a_comment() -> Result<()>
{
    // Arrange
    let w = world().await?;
    let key = w.add_item("Both", Some("Original")).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Both")?.key;
    let before = description_markdown(&w, &issue_key)?;
    w.jira
        .edit_description_by_colleague(&issue_key, &before.replace("Original", "Jira's idea"))?;
    w.edit_item(&key, json!({ "description": "Upheap's plan" })).await?;

    // Act
    for _ in 0..3 {
        w.tick().await?;
    }

    // Assert
    let item = w.item(&key).await?;
    expect_that!(item["description"], eq(&json!("Upheap's plan")));
    let comments: Vec<&str> = item["comments"]
        .as_array()
        .context("no comments")?
        .iter()
        .filter_map(|comment| comment["body"].as_str())
        .collect();
    expect_that!(
        comments,
        elements_are![eq(&format!(
            "**Jira description edited** ({issue_key}), not applied because the context changed here too:\n\nJira's idea"
        ))]
    );
    expect_that!(
        description_markdown(&w, &issue_key)?,
        starts_with("Upheap's plan\n\n---\n\n## Synced from Upheap")
    );
    expect_that!(entries(&w, &key, "comment_added").await?.len(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_description_edited_in_jira_waits_while_an_agent_holds_the_item() -> Result<()> {
    // Arrange: Ada's agent holds her item.
    let w = world().await?;
    let (ada, key) = item_held_for_ada(&w, "Held").await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Held")?.key;
    let before = description_markdown(&w, &issue_key)?;
    let edited = before.replace("Why", "Why, says Jira");
    w.jira.edit_description_by_colleague(&issue_key, &edited)?;

    // Act
    w.tick().await?;
    w.tick().await?;
    let while_held = w.item(&key).await?["description"].clone();
    let edits_while_held = description_edits(&w, &issue_key)?;
    let held_text = description_markdown(&w, &issue_key)?;
    let taken = w
        .app
        .send(
            Method::DELETE,
            &format!("{}/items/{key}/turn", w.heap_url),
            Some(&ada),
            None,
        )
        .await?;
    anyhow::ensure!(taken.status == StatusCode::OK, "take back failed: {}", taken.body);
    for _ in 0..3 {
        w.tick().await?;
    }

    // Assert
    expect_that!(while_held, eq(&json!("Why")));
    expect_that!(edits_while_held, eq(0));
    expect_that!(held_text, eq(&edited));
    expect_that!(w.item(&key).await?["description"], eq(&json!("Why, says Jira")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_description_the_sync_wrote_is_not_taken_for_an_edit_even_when_jira_rewrites_it() -> Result<()> {
    // Arrange
    let w = world().await?;
    w.jira.normalize_descriptions();
    let key = w.add_item("Echo", Some("Plan  the   work")).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Echo")?.key;

    // Act: the create, then an edit of the context here, each rewritten by the fake.
    for _ in 0..2 {
        w.tick().await?;
    }
    w.edit_item(&key, json!({ "description": "Other  words   here" }))
        .await?;
    for _ in 0..3 {
        w.tick().await?;
    }

    // Assert
    let item = w.item(&key).await?;
    expect_that!(item["description"], eq(&json!("Other  words   here")));
    expect_that!(item["comments"], eq(&json!([])));
    expect_that!(description_edits(&w, &issue_key)?, eq(1));
    expect_that!(entries(&w, &key, "item_updated").await?.len(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_jira_description_edit_on_a_full_item_is_noted_on_the_link_after_the_pass() -> Result<()> {
    // Arrange: a full item whose description is edited on both sides.
    let w = world().await?;
    let key = w.add_item("Crowded", Some("Original")).await?;
    w.link().await?;
    w.tick().await?;
    for number in 0..domain::comment::MAX_COMMENTS {
        w.comment(&key, &format!("Comment {number}")).await?;
    }
    w.tick().await?;
    let issue_key = issue_of(&w, "Crowded")?.key;
    let before = description_markdown(&w, &issue_key)?;
    w.jira
        .edit_description_by_colleague(&issue_key, &before.replace("Original", "Jira's idea"))?;
    w.edit_item(&key, json!({ "description": "Upheap's plan" })).await?;

    // Act
    w.tick().await?;

    // Assert
    let error = w.heap().await?["jira_link"]["last_error"].clone();
    expect_that!(
        error.as_str().unwrap_or_default(),
        contains_substring("a Jira description edit wasn't posted")
    );
    expect_that!(
        description_markdown(&w, &issue_key)?,
        starts_with("Upheap's plan\n\n---\n\n## Synced from Upheap")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_description_edited_in_jira_waits_while_the_owners_own_agent_holds_the_item() -> Result<()> {
    // Arrange: the owner's own agent holds the item.
    let w = world().await?;
    let key = w.add_item("Mine", Some("Why")).await?;
    w.app.accept_heap(&w.session, &w.heap_id).await?;
    w.link().await?;
    w.tick().await?;
    let sent = w
        .app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.heap_url),
            Some(&w.session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let heap_ref = w
        .heap_url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = w
        .app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&w.session),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    let issue_key = issue_of(&w, "Mine")?.key;
    let before = description_markdown(&w, &issue_key)?;
    let edited = before.replace("Why", "Why, says Jira");
    w.jira.edit_description_by_colleague(&issue_key, &edited)?;

    // Act
    w.tick().await?;
    w.tick().await?;

    // Assert
    expect_that!(w.item(&key).await?["description"], eq(&json!("Why")));
    expect_that!(description_markdown(&w, &issue_key)?, eq(&edited));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn jira_text_that_matches_the_context_is_not_taken_for_a_conflict() -> Result<()> {
    // Arrange: the context changes here, and Jira already shows the new text, as after a write whose answer was lost.
    let w = world().await?;
    // A list Jira gives back with other markers than the ones sent.
    let key = w.add_item("Lost", Some("Original")).await?;
    w.link().await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Lost")?.key;
    let before = description_markdown(&w, &issue_key)?;
    w.edit_item(&key, json!({ "description": "* New plan\n* Second" }))
        .await?;
    w.jira
        .edit_description_by_colleague(&issue_key, &before.replace("Original", "- New plan\n- Second"))?;

    // Act
    for _ in 0..3 {
        w.tick().await?;
    }

    // Assert
    let item = w.item(&key).await?;
    expect_that!(item["description"], eq(&json!("* New plan\n* Second")));
    expect_that!(item["comments"], eq(&json!([])));
    expect_that!(
        description_markdown(&w, &issue_key)?,
        starts_with("- New plan\n- Second\n\n---\n\n## Synced from Upheap")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_forced_description_overwrite_that_fails_is_sent_again_on_the_next_pass() -> Result<()> {
    // Arrange: a done item, whose context a Jira edit can't become, so the edit is posted as a comment and Jira's
    // description is overwritten, with nothing changed here for the item's own push to write.
    let w = world().await?;
    let key = w.add_item("Finished", Some("Original")).await?;
    w.link().await?;
    w.tick().await?;
    w.edit_item(&key, json!({ "state": "done" })).await?;
    w.tick().await?;
    let issue_key = issue_of(&w, "Finished")?.key;
    let before = description_markdown(&w, &issue_key)?;
    w.jira
        .edit_description_by_colleague(&issue_key, &before.replace("Original", "Jira's idea"))?;
    w.jira.fail_writes_to(&issue_key)?;

    // Act: the overwrite fails once, then Jira takes writes again.
    w.tick().await?;
    w.tick().await?;
    let refused = w.jira.issue(&issue_key)?.refused;
    w.jira.stop_failing_writes_to(&issue_key)?;
    for _ in 0..2 {
        w.tick().await?;
    }

    // Assert
    expect_that!(refused, ge(1));
    expect_that!(
        description_markdown(&w, &issue_key)?,
        starts_with("Original\n\n---\n\n## Synced from Upheap")
    );
    let item = w.item(&key).await?;
    let conflicts: Vec<&str> = item["comments"]
        .as_array()
        .context("no comments")?
        .iter()
        .filter_map(|comment| comment["body"].as_str())
        .filter(|body| body.starts_with("**Jira description edited**"))
        .collect();
    expect_that!(conflicts.len(), eq(1));
    expect_that!(item["description"], eq(&json!("Original")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_row_waiting_on_a_held_item_goes_behind_the_other_rows() -> Result<()> {
    // Arrange: Ada's agent holds her item, whose description is edited in Jira, so its row waits. Another item's
    // row, marked after it, fails with a `5xx` and stays: that ends the tick before the poll, which would mark the held
    // item again (the fake's search ignores its window).
    let w = world().await?;
    let (_ada, held_key) = item_held_for_ada(&w, "Held").await?;
    let (other_key, other_issue) = bad_item(&w, "Other").await?;
    let held_issue = issue_of(&w, "Held")?.key;
    let before = description_markdown(&w, &held_issue)?;
    w.jira
        .edit_description_by_colleague(&held_issue, &before.replace("Why", "Why, says Jira"))?;
    w.tick().await?;
    w.app.clock.advance(domain::Duration::from_minutes(1));
    w.jira.fail_writes_to(&other_issue.key)?;
    w.edit_item(&other_key, json!({ "title": "Other, renamed" })).await?;
    w.app.clock.advance(domain::Duration::from_minutes(1));
    let held_id = w.item(&held_key).await?["id"].as_str().context("no id")?.to_owned();
    let other_id = w.item(&other_key).await?["id"].as_str().context("no id")?.to_owned();
    let queued: Vec<String> = w.app.jira_outbox().await?.into_iter().map(|row| row.0).collect();

    // Act
    w.tick().await?;

    // Assert: the held row headed the pass, and now waits behind the failed one, dated at the pass, with no attempt
    // counted.
    expect_that!(queued, eq(&vec![held_id.clone(), other_id.clone()]));
    let now = w.app.clock.now().as_millis();
    let renamed_at = now - 60_000;
    expect_that!(
        w.app.jira_outbox().await?,
        eq(&vec![(other_id, renamed_at, 1), (held_id, now, 0)])
    );
    Ok(())
}
