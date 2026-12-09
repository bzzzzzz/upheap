//! Leaving a team and blocking it from adding the person again, listing the blocks, and lifting one.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("user has no id")?.to_owned())
}

async fn add_member(app: &TestApp, session: &str, team: &str, user: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        &format!("{}/members", app.team_url(&team).await?),
        Some(session),
        Some(json!({ "user_id": user })),
    )
    .await
}

async fn leave(app: &TestApp, session: &str, team: &str, body: Option<Value>) -> Result<TestResponse> {
    app.send(
        Method::POST,
        &format!("{}/leave", app.team_url(&team).await?),
        Some(session),
        body,
    )
    .await
}

async fn blocks(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me/team-blocks", Some(session), None)
        .await
}

async fn lift(app: &TestApp, session: &str, team: &str) -> Result<TestResponse> {
    app.send(
        Method::DELETE,
        &format!("/api/v1/me/team-blocks/{team}"),
        Some(session),
        None,
    )
    .await
}

/// Ada's team, and Grace, who Ada has added to it.
async fn ada_adds_grace() -> Result<(TestApp, String, String, String, String)> {
    let app = TestApp::start().await?;
    let (ada, _) = app.register("ada@example.test").await?;
    let (grace, _) = app.register("grace@example.test").await?;
    let (team, _) = app.shared_heap(&ada).await?;
    let grace_id = user_id(&app, &grace).await?;
    let added = add_member(&app, &ada, &team, &grace_id).await?;
    anyhow::ensure!(added.status == StatusCode::CREATED, "add failed: {}", added.body);
    Ok((app, ada, grace, team, grace_id))
}

#[gtest]
#[tokio::test]
async fn someone_who_left_with_a_block_can_not_be_added_until_they_lift_it() -> Result<()> {
    // Arrange
    let (app, ada, grace, team, grace_id) = ada_adds_grace().await?;

    // Act
    let left = leave(&app, &grace, &team, Some(json!({ "block_adds": true }))).await?;
    let refused = add_member(&app, &ada, &team, &grace_id).await?;
    let detail = app
        .send(Method::GET, &app.team_url(&team).await?, Some(&ada), None)
        .await?;
    let listed = blocks(&app, &grace).await?;
    let lifted = lift(&app, &grace, &team).await?;
    let listed_after = blocks(&app, &grace).await?;
    let added_again = add_member(&app, &ada, &team, &grace_id).await?;
    let log = app
        .send(
            Method::GET,
            &format!("{}/audit", app.team_url(&team).await?),
            Some(&ada),
            None,
        )
        .await?;

    // Assert
    expect_that!(left.status, eq(StatusCode::NO_CONTENT));
    expect_that!(refused.status, eq(StatusCode::CONFLICT), "{}", refused.body);
    expect_that!(refused.body["code"], eq(&json!("user_not_addable")));
    expect_that!(
        detail.body["members"].as_array().map(Vec::len),
        some(eq(1)),
        "only Ada is in the team"
    );
    expect_that!(listed.status, eq(StatusCode::OK));
    expect_that!(listed.body["blocks"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(listed.body["blocks"][0]["team"]["id"], eq(&json!(team)));
    expect_that!(listed.body["blocks"][0]["team"]["name"], eq(&json!("Shared")));
    expect_that!(lifted.status, eq(StatusCode::NO_CONTENT));
    expect_that!(listed_after.body["blocks"], eq(&json!([])));
    expect_that!(added_again.status, eq(StatusCode::CREATED), "{}", added_again.body);
    let entries = log.body["entries"].as_array().context("no entries")?;
    let left_entry = entries.iter().find(|e| e["action"] == "member_left");
    expect_that!(
        left_entry.map(|e| e["diff"].clone()),
        some(eq(&json!({ "role": "member", "block_adds": true })))
    );
    expect_that!(entries.iter().any(|e| e["action"] == "team_add_block_lifted"), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_with_no_body_or_no_block_writes_no_block() -> Result<()> {
    // Arrange
    let (app, ada, grace, team, grace_id) = ada_adds_grace().await?;

    for body in [
        None,
        Some(Value::Null),
        Some(json!({})),
        Some(json!({ "block_adds": false })),
    ] {
        // Act
        let left = leave(&app, &grace, &team, body).await?;
        let added = add_member(&app, &ada, &team, &grace_id).await?;

        // Assert
        expect_that!(left.status, eq(StatusCode::NO_CONTENT), "{}", left.body);
        expect_that!(added.status, eq(StatusCode::CREATED), "{}", added.body);
    }
    expect_that!(blocks(&app, &grace).await?.body["blocks"], eq(&json!([])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn lifting_a_block_that_is_not_there_succeeds() -> Result<()> {
    // Arrange
    let (app, _, grace, team, _) = ada_adds_grace().await?;
    leave(&app, &grace, &team, Some(json!({ "block_adds": true }))).await?;

    // Act
    let first = lift(&app, &grace, &team).await?;
    let second = lift(&app, &grace, &team).await?;
    let unknown = lift(&app, &grace, "018f0000-0000-7000-8000-000000000000").await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::NO_CONTENT));
    expect_that!(second.status, eq(StatusCode::NO_CONTENT));
    expect_that!(unknown.status, eq(StatusCode::NO_CONTENT));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn joining_through_an_invite_link_lifts_the_block() -> Result<()> {
    // Arrange
    let (app, ada, grace, team, grace_id) = ada_adds_grace().await?;
    leave(&app, &grace, &team, Some(json!({ "block_adds": true }))).await?;
    let link = app
        .send(
            Method::POST,
            &format!("{}/invite-links", app.team_url(&team).await?),
            Some(&ada),
            None,
        )
        .await?;
    let token = link.body["token"].as_str().context("link has no token")?;

    // Act
    let joined = app
        .send(
            Method::POST,
            &format!("/api/v1/invites/{token}/join"),
            Some(&grace),
            None,
        )
        .await?;
    let listed = blocks(&app, &grace).await?;
    leave(&app, &grace, &team, None).await?;
    let added = add_member(&app, &ada, &team, &grace_id).await?;

    // Assert
    expect_that!(joined.status, eq(StatusCode::CREATED), "{}", joined.body);
    expect_that!(listed.body["blocks"], eq(&json!([])));
    expect_that!(added.status, eq(StatusCode::CREATED), "{}", added.body);
    Ok(())
}
