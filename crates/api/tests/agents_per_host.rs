//! A person's agents, named by host: a claim makes one, `GET /me/agents` lists them, and a run records the agent.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::{Value, json};

/// A user with a personal heap in their set and one note sent to an agent.
struct World {
    app: TestApp,
    session: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    Ok(World { app, session })
}

impl World {
    /// Adds a note and sends it to an agent.
    async fn send_note(&self, title: &str) -> Result<()> {
        let heaps = self
            .app
            .send(Method::GET, "/api/v1/me/agent-heaps", Some(&self.session), None)
            .await?;
        let heap_id = heaps.body["heaps"][0]["id"].as_str().context("no heap")?.to_owned();
        let item = self
            .app
            .new_item(&self.session, &heap_id, json!({ "title": title }))
            .await?;
        let key = item["key"].as_str().context("no key")?;
        let url = format!("{}/items/{key}/turn", self.app.heap_url(&heap_id).await?);
        let sent = self
            .app
            .send(Method::POST, &url, Some(&self.session), Some(json!({ "reach": "one" })))
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(())
    }

    async fn claim(&self, body: Value) -> Result<TestResponse> {
        self.app
            .send(Method::POST, "/api/v1/work/runs", Some(&self.session), Some(body))
            .await
    }

    async fn agents(&self) -> Result<Value> {
        let got = self
            .app
            .send(Method::GET, "/api/v1/me/agents", Some(&self.session), None)
            .await?;
        anyhow::ensure!(got.status == StatusCode::OK, "list failed: {}", got.body);
        Ok(got.body["agents"].clone())
    }
}

#[gtest]
#[tokio::test]
async fn a_claim_that_names_an_agent_makes_it() -> Result<()> {
    let w = world().await?;

    let claimed = w.claim(json!({ "agent": "laptop" })).await?;

    expect_that!(claimed.status, eq(StatusCode::OK));
    let now = w.app.services.now().as_millis();
    let agents = w.agents().await?;
    expect_that!(agents.as_array().map(Vec::len), some(eq(1)));
    expect_that!(agents[0]["name"], eq(&json!("laptop")));
    expect_that!(agents[0]["created_at"], eq(&json!(now)));
    expect_that!(agents[0]["last_claim_at"], eq(&json!(now)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_same_name_is_one_agent_and_each_claim_moves_its_last_claim() -> Result<()> {
    let w = world().await?;
    w.claim(json!({ "agent": "laptop" })).await?;
    let made_at = w.app.services.now().as_millis();
    w.app.clock.advance(Duration::from_minutes(5));

    w.claim(json!({ "agent": " laptop " })).await?;
    w.claim(json!({ "agent": "Desk" })).await?;

    let agents = w.agents().await?;
    let names: Vec<&str> = agents
        .as_array()
        .context("no agents")?
        .iter()
        .filter_map(|agent| agent["name"].as_str())
        .collect();
    expect_that!(names, elements_are![eq(&"Desk"), eq(&"laptop")]);
    expect_that!(agents[1]["created_at"], eq(&json!(made_at)));
    expect_that!(agents[1]["last_claim_at"], eq(&json!(w.app.services.now().as_millis())));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_records_the_agent_that_claimed_it_and_none_without_one() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    w.send_note("Second").await?;

    let named = w.claim(json!({ "agent": "laptop" })).await?;
    let unnamed = w.claim(json!({})).await?;

    expect_that!(named.status, eq(StatusCode::CREATED));
    expect_that!(unnamed.status, eq(StatusCode::CREATED));
    let agents = w.agents().await?;
    let run = |response: &TestResponse| {
        Ok::<_, anyhow::Error>(response.body["run"]["id"].as_str().context("no run")?.to_owned())
    };
    expect_that!(
        w.app.run_agent_id(&run(&named)?).await?,
        some(eq(agents[0]["id"].as_str().context("no id")?))
    );
    expect_that!(w.app.run_agent_id(&run(&unnamed)?).await?, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_claim_without_a_name_makes_no_agent() -> Result<()> {
    let w = world().await?;

    w.claim(json!({})).await?;
    w.claim(json!({ "agent": null })).await?;
    w.claim(json!({ "agent": "  " })).await?;

    expect_that!(w.app.count_rows("agents").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_name_that_is_too_long_or_has_a_control_character_is_refused() -> Result<()> {
    let w = world().await?;

    for name in ["x".repeat(65), "lap\ttop".to_owned()] {
        let claimed = w.claim(json!({ "agent": name })).await?;

        expect_that!(claimed.status, eq(StatusCode::UNPROCESSABLE_ENTITY), "{name:?}");
        expect_that!(claimed.body["code"], eq(&json!("invalid_fields")));
        expect_that!(claimed.body["field"], eq(&json!("agent")));
    }
    for path in ["next", "queue", "watches"] {
        let url = format!("/api/v1/work/{path}?agent={}", "x".repeat(65));
        let read = w.app.send(Method::GET, &url, Some(&w.session), None).await?;
        expect_that!(read.status, eq(StatusCode::UNPROCESSABLE_ENTITY), "{path}");
        expect_that!(read.body["field"], eq(&json!("agent")), "{path}");
    }
    expect_that!(w.app.count_rows("agents").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn reading_the_queue_for_an_unknown_agent_makes_none_and_gives_the_default_answer() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;

    let plain = w
        .app
        .send(Method::GET, "/api/v1/work/next", Some(&w.session), None)
        .await?;
    let named = w
        .app
        .send(Method::GET, "/api/v1/work/next?agent=unknown", Some(&w.session), None)
        .await?;

    expect_that!(named.status, eq(StatusCode::OK));
    expect_that!(named.body["item"].is_null(), eq(false));
    expect_that!(named.body, eq(&plain.body));
    expect_that!(w.app.count_rows("agents").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn only_the_callers_agents_are_listed() -> Result<()> {
    let w = world().await?;
    let (other, _) = w.app.register("bob@example.test").await?;
    w.app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&other),
            Some(json!({ "agent": "bobs" })),
        )
        .await?;
    w.claim(json!({ "agent": "laptop" })).await?;

    let agents = w.agents().await?;

    expect_that!(agents.as_array().map(Vec::len), some(eq(1)));
    expect_that!(agents[0]["name"], eq(&json!("laptop")));
    Ok(())
}
