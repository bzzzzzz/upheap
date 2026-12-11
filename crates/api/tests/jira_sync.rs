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

    /// The Jira issues under the epic, by creation.
    fn children(&self) -> Result<Vec<common::fake_jira::FakeIssue>> {
        self.jira.children_of(&self.epic)
    }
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
    expect_that!(
        first_issue.description,
        some(eq(&json!({ "type": "doc", "version": 1, "content": [{
            "type": "paragraph",
            "content": [
                { "type": "text", "text": "Why " },
                { "type": "text", "text": "and", "marks": [{ "type": "strong" }] },
                { "type": "text", "text": " how" },
            ],
        }] })))
    );
    let second_issue = children
        .iter()
        .find(|issue| issue.summary == "Second")
        .context("no Second")?;
    expect_that!(second_issue.description, none());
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
    expect_that!(described.description, some(eq(&doc("New context"))));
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
