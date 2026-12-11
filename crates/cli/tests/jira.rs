//! `upheap jira status`: what it prints before and after the server's first tick, and on a server without Jira.

mod common;

use std::sync::Arc;

use anyhow::{Context, Result};
use common::{TestCli, TestServer};
use domain::Timestamp;
use domain::user::Email;
use googletest::prelude::*;
use serde_json::{Value, json};
use service::SystemRandom;
use service::jira::JiraSettings;
use service::tick::TickSettings;

const OWNER: &str = "owner@example.test";
const TICK_TOKEN: &str = "tick-test-token-0123456789abcdef-0123456789";

/// A fake Jira site that knows one account, on a free local port. Returns the site as `url::Url` writes it.
async fn fake_jira() -> Result<String> {
    let app = axum::Router::new().route(
        "/rest/api/3/myself",
        axum::routing::get(|| async { axum::Json(json!({ "accountId": "557058:abc", "displayName": "Eugene Jay" })) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let site = format!("http://{}/", listener.local_addr()?);
    tokio::spawn(async move { axum::serve(listener, app).await });
    Ok(site)
}

/// A server set up with the fake site and a tick token.
async fn server_with_jira() -> Result<TestServer> {
    let site = fake_jira().await?;
    let client = jira::Client::new(
        url::Url::parse(&site)?,
        "bot@example.test".to_owned(),
        "token".to_owned(),
    )?;
    let settings = JiraSettings::new(Arc::new(client), site, Email::parse(OWNER)?);
    TestServer::start_configured(
        Arc::new(SystemRandom),
        Timestamp::from_millis(common::START).context("start in range")?,
        move |config| {
            config.tick = Some(TickSettings::new(TICK_TOKEN));
            config.jira = Some(settings);
        },
        |router| router,
    )
    .await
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
