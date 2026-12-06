//! How a person opens items from a list (`PUT /me/item-opening`): `item_opening` on `GET /me`, and its audit entry in
//! the personal team.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

async fn put(app: &TestApp, session: Option<&str>, body: Value) -> Result<TestResponse> {
    app.send(Method::PUT, "/api/v1/me/item-opening", session, Some(body))
        .await
}

async fn me(app: &TestApp, session: &str) -> Result<Value> {
    Ok(app.send(Method::GET, "/api/v1/me", Some(session), None).await?.body)
}

/// The `item_opening_changed` diffs about the user, oldest first.
async fn entries(app: &TestApp, session: &str) -> Result<Vec<Value>> {
    let user = me(app, session).await?["user"]["id"]
        .as_str()
        .context("no user")?
        .to_owned();
    Ok(app
        .audit_entries(&user)
        .await?
        .into_iter()
        .filter(|(action, _)| action == "item_opening_changed")
        .map(|(_, diff)| diff)
        .collect())
}

#[gtest]
#[tokio::test]
async fn a_new_user_opens_items_in_the_pane() -> Result<()> {
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;

    expect_that!(me(&app, &session).await?["item_opening"], eq(&json!("pane")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn setting_full_screen_shows_on_me_and_setting_it_again_writes_no_second_entry() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;

    // Act
    let set = put(&app, Some(&session), json!({ "item_opening": "full_screen" })).await?;
    let again = put(&app, Some(&session), json!({ "item_opening": "full_screen" })).await?;

    // Assert
    expect_that!(set.status, eq(StatusCode::NO_CONTENT));
    expect_that!(again.status, eq(StatusCode::NO_CONTENT));
    expect_that!(me(&app, &session).await?["item_opening"], eq(&json!("full_screen")));
    expect_that!(
        entries(&app, &session).await?,
        elements_are![eq(
            &json!({ "item_opening": { "before": "pane", "after": "full_screen" } })
        )]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn setting_the_pane_again_works_and_writes_a_second_entry() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    put(&app, Some(&session), json!({ "item_opening": "full_screen" })).await?;

    // Act
    let back = put(&app, Some(&session), json!({ "item_opening": "pane" })).await?;

    // Assert
    expect_that!(back.status, eq(StatusCode::NO_CONTENT));
    expect_that!(me(&app, &session).await?["item_opening"], eq(&json!("pane")));
    expect_that!(
        entries(&app, &session).await?,
        elements_are![
            eq(&json!({ "item_opening": { "before": "pane", "after": "full_screen" } })),
            eq(&json!({ "item_opening": { "before": "full_screen", "after": "pane" } })),
        ]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_entry_is_in_the_personal_teams_log() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let (shared, _) = app.shared_heap(&session).await?;

    // Act
    put(&app, Some(&session), json!({ "item_opening": "full_screen" })).await?;

    // Assert
    expect_that!(entries(&app, &session).await?.len(), eq(1));
    let team_log = app.audit_entries(&shared).await?;
    expect_that!(
        team_log.iter().any(|(action, _)| action == "item_opening_changed"),
        eq(false)
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unknown_value_is_refused_and_signed_out_is_unauthenticated() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;

    // Act
    let unknown = put(&app, Some(&session), json!({ "item_opening": "sideways" })).await?;
    let signed_out = put(&app, None, json!({ "item_opening": "pane" })).await?;

    // Assert
    expect_that!(unknown.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(unknown.body["code"], eq(&json!("value_unknown")));
    expect_that!(signed_out.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}
