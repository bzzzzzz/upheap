//! The notifications an admin's adding someone to a team makes: listing them, acknowledging one or all, and what
//! makes none.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::{Value, json};

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("user has no id")?.to_owned())
}

async fn make_team(app: &TestApp, session: &str, name: &str) -> Result<String> {
    let made = app
        .send(
            Method::POST,
            "/api/v1/teams",
            Some(session),
            Some(json!({ "name": name })),
        )
        .await?;
    Ok(made.body["id"].as_str().context("team has no id")?.to_owned())
}

async fn add(app: &TestApp, session: &str, team: &str, user: &str) -> Result<()> {
    let added = app
        .send(
            Method::POST,
            &format!("{}/members", app.team_url(team).await?),
            Some(session),
            Some(json!({ "user_id": user })),
        )
        .await?;
    anyhow::ensure!(added.status == StatusCode::CREATED, "add failed: {}", added.body);
    Ok(())
}

async fn list(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me/notifications", Some(session), None)
        .await
}

async fn acknowledge(app: &TestApp, session: &str, id: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        &format!("/api/v1/me/notifications/{id}/acknowledge"),
        Some(session),
        None,
    )
    .await
}

fn names(response: &TestResponse) -> Vec<Value> {
    response.body["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row["team_added"]["team"]["name"].clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Ada, who has a team called Ops, and Grace, whom Ada adds to it.
async fn ada_adds_grace() -> Result<(TestApp, String, String, String, String)> {
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada Lovelace").await?;
    let (grace, _) = app.register("grace@example.test").await?;
    let team = make_team(&app, &ada, "Ops").await?;
    let grace_id = user_id(&app, &grace).await?;
    add(&app, &ada, &team, &grace_id).await?;
    Ok((app, ada, grace, team, grace_id))
}

#[gtest]
#[tokio::test]
async fn adding_someone_tells_them_and_nobody_else() -> Result<()> {
    // Arrange
    let (app, ada, grace, team, _) = ada_adds_grace().await?;

    // Act
    let graces = list(&app, &grace).await?;
    let adas = list(&app, &ada).await?;

    // Assert
    expect_that!(graces.status, eq(StatusCode::OK), "{}", graces.body);
    expect_that!(graces.body["unacknowledged"], eq(&json!(1)));
    let rows = graces.body["rows"].as_array().context("no rows")?;
    expect_that!(rows, len(eq(1)));
    expect_that!(rows[0]["kind"], eq(&json!("team_added")));
    expect_that!(rows[0]["acknowledged_at"], eq(&Value::Null));
    expect_that!(rows[0]["created_label"], eq(&json!("today")));
    expect_that!(rows[0]["team_added"]["team"]["id"], eq(&json!(team)));
    expect_that!(rows[0]["team_added"]["team"]["name"], eq(&json!("Ops")));
    expect_that!(
        rows[0]["team_added"]["actor"]["display_name"],
        eq(&json!("Ada Lovelace"))
    );
    expect_that!(rows[0]["team_added"]["membership"], eq(&json!("member")));
    expect_that!(adas.body, eq(&json!({ "unacknowledged": 0, "rows": [] })));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn acknowledging_keeps_the_row_and_doing_it_twice_changes_nothing() -> Result<()> {
    // Arrange
    let (app, _, grace, _, _) = ada_adds_grace().await?;
    let id = list(&app, &grace).await?.body["rows"][0]["id"]
        .as_str()
        .context("no id")?
        .to_owned();

    // Act
    let first = acknowledge(&app, &grace, &id).await?;
    app.clock.advance(Duration::from_minutes(5));
    let second = acknowledge(&app, &grace, &id).await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::OK), "{}", first.body);
    expect_that!(first.body["unacknowledged"], eq(&json!(0)));
    expect_that!(first.body["rows"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(first.body["rows"][0]["acknowledged_at"].is_i64(), eq(true));
    expect_that!(second.status, eq(StatusCode::OK));
    expect_that!(second.body, eq(&first.body));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unacknowledged_come_first_and_newest_first_within_each_group() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (ada, _) = app.register("ada@example.test").await?;
    let (grace, _) = app.register("grace@example.test").await?;
    let grace_id = user_id(&app, &grace).await?;
    for name in ["One", "Two", "Three"] {
        let team = make_team(&app, &ada, name).await?;
        add(&app, &ada, &team, &grace_id).await?;
        app.clock.advance(Duration::from_minutes(1));
    }
    let newest = list(&app, &grace).await?.body["rows"][0]["id"]
        .as_str()
        .context("no id")?
        .to_owned();

    // Act
    let before = list(&app, &grace).await?;
    let one_seen = acknowledge(&app, &grace, &newest).await?;
    let all_seen = app
        .send(Method::POST, "/api/v1/me/notifications/acknowledge", Some(&grace), None)
        .await?;

    // Assert
    expect_that!(names(&before), eq(&vec![json!("Three"), json!("Two"), json!("One")]));
    expect_that!(one_seen.body["unacknowledged"], eq(&json!(2)));
    expect_that!(names(&one_seen), eq(&vec![json!("Two"), json!("One"), json!("Three")]));
    expect_that!(all_seen.status, eq(StatusCode::OK), "{}", all_seen.body);
    expect_that!(all_seen.body["unacknowledged"], eq(&json!(0)));
    expect_that!(all_seen.body["rows"].as_array().map(Vec::len), some(eq(3)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn someone_else_s_notification_is_not_found_and_stays_unacknowledged() -> Result<()> {
    // Arrange
    let (app, _, grace, _, _) = ada_adds_grace().await?;
    let (carol, _) = app.register("carol@example.test").await?;
    let id = list(&app, &grace).await?.body["rows"][0]["id"]
        .as_str()
        .context("no id")?
        .to_owned();

    // Act
    let refused = acknowledge(&app, &carol, &id).await?;
    let after = list(&app, &grace).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::NOT_FOUND), "{}", refused.body);
    expect_that!(refused.body["code"], eq(&json!("not_found")));
    expect_that!(after.body["unacknowledged"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_or_being_removed_is_told_and_the_row_stays() -> Result<()> {
    // Arrange
    let (app, ada, grace, team, grace_id) = ada_adds_grace().await?;
    let other = make_team(&app, &ada, "Design").await?;
    add(&app, &ada, &other, &grace_id).await?;

    // Act
    let left = app
        .send(
            Method::POST,
            &format!("{}/leave", app.team_url(&team).await?),
            Some(&grace),
            None,
        )
        .await?;
    let removed = app
        .send(
            Method::DELETE,
            &app.member_url(&other, &grace_id).await?,
            Some(&ada),
            None,
        )
        .await?;
    let listed = list(&app, &grace).await?;

    // Assert
    expect_that!(left.status, eq(StatusCode::NO_CONTENT));
    expect_that!(removed.status, eq(StatusCode::NO_CONTENT));
    expect_that!(listed.body["rows"].as_array().map(Vec::len), some(eq(2)));
    let membership = |name: &str| {
        listed.body["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["team_added"]["team"]["name"] == json!(name)))
            .map(|row| row["team_added"]["membership"].clone())
    };
    expect_that!(membership("Ops"), some(eq(&json!("left"))));
    expect_that!(membership("Design"), some(eq(&json!("removed"))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn making_a_team_or_joining_by_an_invite_link_makes_none() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (ada, _) = app.register("ada@example.test").await?;
    let (grace, _) = app.register("grace@example.test").await?;
    let team = make_team(&app, &ada, "Ops").await?;
    let made = app
        .send(
            Method::POST,
            &format!("{}/invite-links", app.team_url(&team).await?),
            Some(&ada),
            None,
        )
        .await?;
    let token = made.body["token"].as_str().context("link has no token")?.to_owned();

    // Act
    let joined = app
        .send(
            Method::POST,
            &format!("/api/v1/invites/{token}/join"),
            Some(&grace),
            None,
        )
        .await?;
    let registered = app
        .send(
            Method::POST,
            &format!("/api/v1/invites/{token}/register"),
            None,
            Some(json!({
                "email": "sam@example.test",
                "username": "sam",
                "display_name": "Sam",
                "password": "a long test password",
            })),
        )
        .await?;

    // Assert
    expect_that!(joined.status, eq(StatusCode::CREATED), "{}", joined.body);
    expect_that!(registered.status, eq(StatusCode::CREATED), "{}", registered.body);
    expect_that!(app.count_rows("notifications").await?, eq(0));
    Ok(())
}
