//! `upheap jira`: what status prints before and after the server's first tick, linking, syncing and unlinking a heap,
//! and every command on a server without Jira.

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use common::{TestCli, TestServer};
use domain::Timestamp;
use domain::user::Email;
use googletest::prelude::*;
use serde_json::{Value, json};
use service::SystemRandom;
use service::jira::JiraSettings;
use service::tick::TickSettings;

const OWNER: &str = "ada@example.test";
const TICK_TOKEN: &str = "tick-test-token-0123456789abcdef-0123456789";

/// A fake Jira site on a free local port that knows one account, one epic (`PROJ-1`) and the issues made under it.
/// Returns the site as `url::Url` writes it, and the bodies of the creates it took.
async fn fake_jira() -> Result<(String, Arc<Mutex<Vec<Value>>>)> {
    let made = Arc::new(AtomicU32::new(0));
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let recorded = bodies.clone();
    let app = axum::Router::new()
        .route(
            "/rest/api/3/myself",
            axum::routing::get(|| async {
                axum::Json(json!({ "accountId": "557058:abc", "displayName": "Eugene Jay" }))
            }),
        )
        .route(
            "/rest/api/3/issue/{key}",
            axum::routing::get(|axum::extract::Path(key): axum::extract::Path<String>| async move {
                let epic = key == "PROJ-1";
                axum::Json(json!({
                    "id": if epic { "10".to_owned() } else { key.clone() },
                    "key": if epic { key.clone() } else { format!("PROJ-{key}") },
                    "fields": {
                        "issuetype": { "name": if epic { "Epic" } else { "Task" }, "hierarchyLevel": i32::from(epic) },
                        "project": { "id": "1" },
                        "status": { "name": "To Do", "statusCategory": { "key": "new" } },
                    },
                }))
            }),
        )
        .route(
            "/rest/api/3/issue",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let made = made.clone();
                let recorded = recorded.clone();
                async move {
                    recorded.lock().unwrap_or_else(PoisonError::into_inner).push(body);
                    let n = made.fetch_add(1, Ordering::SeqCst) + 100;
                    (
                        axum::http::StatusCode::CREATED,
                        axum::Json(json!({ "id": n.to_string(), "key": format!("PROJ-{n}") })),
                    )
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let site = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok((site, bodies))
}

/// A server set up with the fake site and a tick token.
async fn server_with_jira() -> Result<TestServer> {
    Ok(server_with_recording_jira().await?.0)
}

/// [`server_with_jira`], and the bodies of the creates the fake takes.
async fn server_with_recording_jira() -> Result<(TestServer, Arc<Mutex<Vec<Value>>>)> {
    let (site, bodies) = fake_jira().await?;
    let client = jira::Client::new(
        url::Url::parse(&site)?,
        "bot@example.test".to_owned(),
        "token".to_owned(),
    )?;
    let settings = JiraSettings::new(Arc::new(client), site, Email::parse(OWNER)?);
    let server = TestServer::start_configured(
        Arc::new(SystemRandom),
        Timestamp::from_millis(common::START).context("start in range")?,
        move |config| {
            config.tick = Some(TickSettings::new(TICK_TOKEN));
            config.jira = Some(settings);
        },
        |router| router,
    )
    .await?;
    Ok((server, bodies))
}

async fn tick(server: &TestServer) -> Result<Value> {
    let response = reqwest::Client::new()
        .post(format!("{}/internal/tick", server.url))
        .bearer_auth(TICK_TOKEN)
        .json(&json!({}))
        .send()
        .await?;
    Ok(response.json().await?)
}

#[gtest]
#[tokio::test]
async fn status_says_the_account_is_unchecked_until_the_first_tick() -> Result<()> {
    // Arrange
    let server = server_with_jira().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let human = cli.run(&["jira", "status"]).await;
    let quiet = cli.run(&["jira", "status", "-q"]).await;

    // Assert
    expect_that!(human.exited(0), eq(true));
    expect_that!(human.stdout, contains_substring("Site"));
    expect_that!(human.stdout, contains_substring("http://127.0.0.1:"));
    expect_that!(human.stdout, contains_substring("Account"));
    expect_that!(
        human.stdout,
        contains_substring("not yet: the server's first tick checks the account")
    );
    expect_that!(quiet.stdout, eq("unchecked\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn status_shows_the_account_after_a_tick() -> Result<()> {
    // Arrange
    let server = server_with_jira().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = TestCli::signed_in(&server, &ada).await?;
    let ticked = tick(&server).await?;

    // Act
    let human = cli.run(&["jira", "status"]).await;
    let json = cli.run(&["jira", "status", "--json"]).await;
    let quiet = cli.run(&["jira", "status", "--quiet"]).await;
    let body: Value = serde_json::from_str(&json.stdout)?;

    // Assert
    expect_that!(ticked["jobs"][0]["outcome"].as_str(), some(eq("ran")));
    expect_that!(human.exited(0), eq(true));
    expect_that!(human.stdout, contains_substring("Eugene Jay (557058:abc)"));
    expect_that!(human.stdout, contains_substring("2027-01-01 12:00 UTC: ok"));
    expect_that!(json.exited(0), eq(true));
    expect_that!(body["check"]["status"].as_str(), some(eq("ok")));
    expect_that!(body["check"]["account"]["account_id"].as_str(), some(eq("557058:abc")));
    expect_that!(quiet.stdout, eq("ok\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_server_without_jira_says_so_and_exits_4() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let outcome = cli.run(&["jira", "status"]).await;

    // Assert
    expect_that!(outcome.exited(4), eq(true));
    expect_that!(
        outcome.stderr,
        contains_substring("error: this server has no Jira sync")
    );
    expect_that!(
        outcome.stderr,
        contains_substring("hint: the operator turns it on with the UPHEAP_JIRA_* settings")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn link_sync_show_and_unlink_a_heap() -> Result<()> {
    // Arrange
    let server = server_with_jira().await?;
    let (ada, _) = common::ada_with_items(&server).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let linked = cli
        .run(&["jira", "link", common::HEAP, "proj-1", "--issue-type", "Task"])
        .await;
    let shown = cli.run(&["heap", "show", common::HEAP]).await;
    let synced = cli.run(&["jira", "sync", common::HEAP]).await;
    let json = cli.run(&["jira", "sync", common::HEAP, "--json"]).await;
    let unlinked = cli.run(&["jira", "unlink", common::HEAP]).await;
    let shown_after = cli.run(&["heap", "show", common::HEAP]).await;
    let unlinked_again = cli.run(&["jira", "unlink", common::HEAP]).await;
    let synced_again = cli.run(&["jira", "sync", common::HEAP]).await;

    // Assert
    expect_that!(linked.exited(0), eq(true));
    expect_that!(
        linked.stdout,
        contains_substring("Linked ada/personal to PROJ-1 (http://127.0.0.1:")
    );
    expect_that!(
        linked.stdout,
        contains_substring(
            "browse/PROJ-1). The next tick creates its issues; `upheap jira sync ada/personal` does it now."
        )
    );
    expect_that!(shown.stdout, contains_substring("Jira epic: PROJ-1 http://127.0.0.1:"));
    expect_that!(
        synced.stdout,
        eq("Pushed 3 items, 0 failed, 0 left for the next tick.\n")
    );
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body, eq(&json!({ "pushed": 0, "failed": 0, "left": 0 })));
    expect_that!(
        unlinked.stdout,
        eq("Unlinked ada/personal from its Jira epic. The Jira issues stay as they are.\n")
    );
    expect_that!(shown_after.stdout, not(contains_substring("Jira epic")));
    expect_that!(unlinked_again.exited(4), eq(true));
    expect_that!(
        unlinked_again.stderr,
        contains_substring("error: ada/personal isn't linked to a Jira epic")
    );
    expect_that!(synced_again.exited(4), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn linking_something_that_is_not_an_epic_is_refused() -> Result<()> {
    // Arrange
    let server = server_with_jira().await?;
    let (ada, _) = common::ada_with_items(&server).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let outcome = cli.run(&["jira", "link", common::HEAP, "PROJ-7"]).await;

    // Assert
    expect_that!(outcome.exited(0), eq(false));
    expect_that!(outcome.stderr, contains_substring("PROJ-7 is a Task, not an epic"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_server_without_jira_refuses_a_link() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = common::ada_with_items(&server).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let link = cli.run(&["jira", "link", common::HEAP, "PROJ-1"]).await;

    // Assert
    expect_that!(link.exited(4), eq(true));
    expect_that!(link.stderr, contains_substring("error: this server has no Jira sync"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_priority_map_is_sent_with_the_link_and_the_push_writes_its_names() -> Result<()> {
    // Arrange: the heap's items are critical, expected and an idea.
    let (server, bodies) = server_with_recording_jira().await?;
    let (ada, _) = common::ada_with_items(&server).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let linked = cli
        .run(&[
            "jira",
            "link",
            common::HEAP,
            "PROJ-1",
            "--priority-map",
            "expected=High,critical=Urgent",
        ])
        .await;
    let synced = cli.run(&["jira", "sync", common::HEAP]).await;

    // Assert
    expect_that!(linked.exited(0), eq(true));
    expect_that!(synced.exited(0), eq(true));
    let bodies = bodies.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut priorities: Vec<String> = bodies
        .iter()
        .filter_map(|body| body["fields"]["priority"]["name"].as_str().map(str::to_owned))
        .collect();
    priorities.sort();
    expect_that!(priorities, elements_are![eq("High"), eq("Lowest"), eq("Urgent")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_malformed_priority_map_is_refused_before_any_request() -> Result<()> {
    // Arrange
    let server = server_with_jira().await?;
    let (ada, _) = common::ada_with_items(&server).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let no_name = cli
        .run(&["jira", "link", common::HEAP, "PROJ-1", "--priority-map", "idea"])
        .await;
    let bad_need = cli
        .run(&["jira", "link", common::HEAP, "PROJ-1", "--priority-map", "urgent=High"])
        .await;
    let shown = cli.run(&["heap", "show", common::HEAP]).await;

    // Assert
    expect_that!(no_name.exited(0), eq(false));
    expect_that!(
        no_name.stderr,
        contains_substring("--priority-map takes NEED=NAME pairs")
    );
    expect_that!(bad_need.exited(0), eq(false));
    expect_that!(
        bad_need.stderr,
        contains_substring("--priority-map takes NEED=NAME pairs")
    );
    expect_that!(shown.stdout, not(contains_substring("Jira epic")));
    Ok(())
}
