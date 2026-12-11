//! The scheduled tick and the Jira account check it runs, against a fake Jira site.

mod common;

use std::time::Duration;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use common::fake_jira::{ACCOUNT_ID, DISPLAY_NAME, FakeJira};
use common::{TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

const TOKEN: &str = "tick-test-token-0123456789abcdef-0123456789";

async fn tick_with(app: &TestApp, authorization: Option<&str>) -> Result<TestResponse> {
    match authorization {
        Some(value) => {
            app.send_with(Method::POST, "/internal/tick", None, None, &[("authorization", value)])
                .await
        }
        None => app.send_with(Method::POST, "/internal/tick", None, None, &[]).await,
    }
}

async fn tick(app: &TestApp) -> Result<TestResponse> {
    tick_with(app, Some(&format!("Bearer {TOKEN}"))).await
}

async fn jira_status(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/jira", Some(session), None).await
}

/// A server with the tick and the fake site, and a signed-in person.
async fn with_jira() -> Result<(TestApp, FakeJira, String)> {
    let base = TestApp::start().await?;
    let (session, _) = base.register("ada@example.test").await?;
    let jira = FakeJira::start().await?;
    let app = base.with_tick(Some(TOKEN), Some(jira.settings("ada@example.test")?));
    Ok((app, jira, session))
}

fn outcome(response: &TestResponse) -> Value {
    response.body["jobs"][0].clone()
}

#[gtest]
#[tokio::test]
async fn the_endpoint_is_absent_without_a_token() -> Result<()> {
    let app = TestApp::start().await?;

    let response = tick_with(&app, Some(&format!("Bearer {TOKEN}"))).await?;

    expect_that!(response.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_missing_or_wrong_token_is_unauthorized() -> Result<()> {
    let app = TestApp::start().await?.with_tick(Some(TOKEN), None);

    let missing = tick_with(&app, None).await?;
    let wrong = tick_with(&app, Some("Bearer not-the-token")).await?;
    let other_scheme = tick_with(&app, Some(&format!("Basic {TOKEN}"))).await?;

    expect_that!(missing.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(wrong.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(other_scheme.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn without_jira_the_tick_runs_no_jobs() -> Result<()> {
    let app = TestApp::start().await?.with_tick(Some(TOKEN), None);

    let response = tick_with(&app, Some(&format!("bearer {TOKEN}"))).await?;

    expect_that!(response.status, eq(StatusCode::OK));
    expect_that!(response.body, eq(&json!({ "jobs": [] })));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_first_tick_checks_the_account_and_a_good_check_stands_for_ten_minutes() -> Result<()> {
    let (app, jira, session) = with_jira().await?;
    let unchecked = jira_status(&app, &session).await?;

    let first = tick(&app).await?;
    let shown = jira_status(&app, &session).await?;
    let second = tick(&app).await?;
    app.clock.advance(domain::Duration::from_minutes(10));
    let third = tick(&app).await?;

    expect_that!(unchecked.status, eq(StatusCode::OK));
    expect_that!(unchecked.body["site"], eq(&json!(jira.site)));
    expect_that!(unchecked.body["check"], eq(&Value::Null));
    expect_that!(
        outcome(&first),
        eq(&json!({ "name": "jira", "outcome": "ran", "error": null }))
    );
    expect_that!(shown.body["check"]["status"], eq(&json!("ok")));
    expect_that!(
        shown.body["check"]["account"],
        eq(&json!({ "account_id": ACCOUNT_ID, "display_name": DISPLAY_NAME }))
    );
    expect_that!(shown.body["check"]["message"], eq(&Value::Null));
    expect_that!(outcome(&second)["outcome"], eq(&json!("ran")));
    expect_that!(outcome(&third)["outcome"], eq(&json!("ran")));
    // The first and the third tick called Jira; the second found a good check.
    expect_that!(jira.requests(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refused_token_shows_as_refused_and_is_tried_again_on_every_tick() -> Result<()> {
    let (app, jira, session) = with_jira().await?;
    jira.answer_with(401);

    let first = tick(&app).await?;
    let shown = jira_status(&app, &session).await?;
    let second = tick(&app).await?;
    jira.answer_with(200);
    let fixed = tick(&app).await?;
    let after = jira_status(&app, &session).await?;

    expect_that!(
        outcome(&first),
        eq(&json!({ "name": "jira", "outcome": "failed", "error": "Jira refused the token" }))
    );
    expect_that!(shown.body["check"]["status"], eq(&json!("refused")));
    expect_that!(shown.body["check"]["message"], eq(&json!("Jira refused the token")));
    expect_that!(shown.body["check"]["account"], eq(&Value::Null));
    expect_that!(outcome(&second)["outcome"], eq(&json!("failed")));
    expect_that!(outcome(&fixed)["outcome"], eq(&json!("ran")));
    expect_that!(after.body["check"]["status"], eq(&json!("ok")));
    expect_that!(jira.requests(), eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unusable_answer_shows_as_failed_and_hides_the_account_of_an_earlier_good_check() -> Result<()> {
    let (app, jira, session) = with_jira().await?;
    tick(&app).await?;
    app.clock.advance(domain::Duration::from_minutes(10));
    jira.answer_with(500);

    let response = tick(&app).await?;
    let shown = jira_status(&app, &session).await?;

    expect_that!(outcome(&response)["outcome"], eq(&json!("failed")));
    expect_that!(shown.body["check"]["status"], eq(&json!("failed")));
    expect_that!(
        shown.body["check"]["message"],
        eq(&json!("Jira answered with status 500"))
    );
    expect_that!(shown.body["check"]["account"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn two_ticks_at_once_run_the_job_once() -> Result<()> {
    let (app, jira, _) = with_jira().await?;
    jira.answer_after(Duration::from_millis(500));

    let (a, b) = tokio::join!(tick(&app), tick(&app));
    let mut outcomes = vec![
        outcome(&a?)["outcome"].as_str().unwrap_or_default().to_owned(),
        outcome(&b?)["outcome"].as_str().unwrap_or_default().to_owned(),
    ];
    outcomes.sort();

    expect_that!(outcomes, elements_are![eq("busy"), eq("ran")]);
    expect_that!(jira.requests(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_check_of_an_older_site_is_ignored() -> Result<()> {
    let (app, _jira, session) = with_jira().await?;
    tick(&app).await?;
    let other = FakeJira::start().await?;
    let moved = app.with_tick(Some(TOKEN), Some(other.settings("ada@example.test")?));

    let shown = jira_status(&moved, &session).await?;

    expect_that!(shown.body["site"], eq(&json!(other.site)));
    expect_that!(shown.body["check"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn jira_is_not_found_when_the_server_has_none() -> Result<()> {
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;

    let response = jira_status(&app, &session).await?;
    let signed_out = app.send(Method::GET, "/api/v1/jira", None, None).await?;

    expect_that!(response.status, eq(StatusCode::NOT_FOUND));
    expect_that!(response.body["code"], eq(&json!("not_found")));
    expect_that!(signed_out.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}
