//! A person's agents, named by host: a claim makes one, `GET /me/agents` lists them, and a run records the agent.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use domain::Duration;
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

/// A user with a personal heap in their set and one note sent to an agent.
struct World {
    app: TestApp,
    session: String,
    /// The personal heap, in the default set.
    heap: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    Ok(World { app, session, heap })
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

    /// Makes a heap in the personal team and returns its ID.
    async fn make_heap(&self, name: &str) -> Result<String> {
        let heaps = self
            .app
            .send(Method::GET, "/api/v1/me/agent-heaps", Some(&self.session), None)
            .await?;
        let team = heaps.body["heaps"][0]["team_slug"]
            .as_str()
            .context("no team")?
            .to_owned();
        let made = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/teams/{team}/heaps"),
                Some(&self.session),
                Some(json!({ "name": name })),
            )
            .await?;
        anyhow::ensure!(made.status == StatusCode::CREATED, "make heap failed: {}", made.body);
        Ok(made.body["id"].as_str().context("no id")?.to_owned())
    }

    /// Adds an item to `heap` and sends it to an agent, and returns its key.
    async fn send_in(&self, heap: &str, title: &str) -> Result<String> {
        let item = self
            .app
            .new_item(&self.session, heap, json!({ "title": title, "description": "Why" }))
            .await?;
        let key = item["key"].as_str().context("no key")?.to_owned();
        let sent = self
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/turn", self.app.heap_url(heap).await?),
                Some(&self.session),
                Some(json!({ "reach": "one" })),
            )
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(key)
    }

    /// The item `key` of `heap`.
    async fn item(&self, heap: &str, key: &str) -> Result<Value> {
        let url = format!("{}/items/{key}", self.app.heap_url(heap).await?);
        Ok(self.app.send(Method::GET, &url, Some(&self.session), None).await?.body)
    }

    /// `PUT` or `DELETE` of `heap` in the own heaps of `agent`, or the default set without one.
    async fn write_set(&self, method: Method, heap: &str, query: &str) -> Result<TestResponse> {
        let url = format!("{}/agent?{query}", self.app.heap_url(heap).await?);
        self.app.send(method, &url, Some(&self.session), None).await
    }

    async fn add_own(&self, heap: &str, agent: &str) -> Result<TestResponse> {
        self.write_set(Method::PUT, heap, &format!("agent={agent}")).await
    }

    async fn remove_own(&self, heap: &str, agent: &str, take_back: bool) -> Result<TestResponse> {
        self.write_set(Method::DELETE, heap, &format!("agent={agent}&take_back={take_back}"))
            .await
    }

    async fn remove_agent(&self, agent: &str, take_back: bool) -> Result<TestResponse> {
        let url = format!("/api/v1/me/agents/{agent}?take_back={take_back}");
        self.app.send(Method::DELETE, &url, Some(&self.session), None).await
    }

    /// The key of the item a claim by `agent` gets, `None` when it gets nothing.
    async fn claimed_key(&self, agent: Option<&str>) -> Result<Option<String>> {
        let body = agent.map_or_else(|| json!({}), |name| json!({ "agent": name }));
        let claimed = self.claim(body).await?;
        anyhow::ensure!(claimed.status.is_success(), "claim failed: {}", claimed.body);
        Ok(claimed.body["run"]["item"]["key"].as_str().map(str::to_owned))
    }

    async fn claim(&self, body: Value) -> Result<TestResponse> {
        self.app
            .send(Method::POST, "/api/v1/work/runs", Some(&self.session), Some(body))
            .await
    }

    /// Claims as `agent` and ends the run as limited with `limit` fields added to the finish body. Returns the run's
    /// item key.
    async fn limited_run(&self, agent: &str, limit: Value) -> Result<String> {
        let claimed = self.claim(json!({ "agent": agent })).await?;
        anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
        let run = claimed.body["run"]["id"].as_str().context("no run")?;
        let mut body = limit;
        body["limited"] = json!(true);
        let finished = self
            .app
            .send(
                Method::POST,
                &format!("/api/v1/work/runs/{run}/finish"),
                Some(&self.session),
                Some(body),
            )
            .await?;
        anyhow::ensure!(finished.status == StatusCode::OK, "finish failed: {}", finished.body);
        Ok(claimed.body["run"]["item"]["key"]
            .as_str()
            .context("no key")?
            .to_owned())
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
async fn the_agents_list_says_in_days_how_long_ago_a_claim_named_the_agent() -> Result<()> {
    let w = world().await?;
    w.claim(json!({ "agent": "laptop" })).await?;

    let agents = w.agents().await?;

    expect_that!(agents[0]["last_claim_label"], eq(&json!("today")));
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

fn heap_ids(heaps: &Value) -> Vec<String> {
    heaps.as_array().map_or_else(Vec::new, |heaps| {
        heaps
            .iter()
            .filter_map(|heap| heap["id"].as_str().map(str::to_owned))
            .collect()
    })
}

#[gtest]
#[tokio::test]
async fn an_agent_with_own_heaps_takes_work_from_them_and_not_from_the_default_set() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    let added = w.add_own(&h, "laptop").await?;
    let in_h = w.send_in(&h, "In the blog").await?;
    let first = w.send_in(&w.heap, "First default").await?;
    let second = w.send_in(&w.heap, "Second default").await?;

    let laptop = w.claimed_key(Some("laptop")).await?;
    let laptop_again = w.claimed_key(Some("laptop")).await?;
    let desk = w.claimed_key(Some("desk")).await?;
    let anonymous = w.claimed_key(None).await?;

    expect_that!(added.status, eq(StatusCode::OK));
    expect_that!(added.body["changed"], eq(true));
    expect_that!(laptop, some(eq(&in_h)));
    expect_that!(laptop_again, none());
    let mut rest = [desk, anonymous].map(|key| key.unwrap_or_default());
    rest.sort();
    let mut defaults = [first, second];
    defaults.sort();
    expect_that!(rest, eq(&defaults));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_send_counts_a_heap_that_is_only_in_an_agents_own_heaps() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;

    let item = w
        .app
        .new_item(&w.session, &h, json!({ "title": "In the blog", "description": "Why" }))
        .await?;
    let key = item["key"].as_str().context("no key")?;
    let sent = w
        .app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.app.heap_url(&h).await?),
            Some(&w.session),
            Some(json!({ "reach": "one" })),
        )
        .await?;

    expect_that!(sent.status, eq(StatusCode::CREATED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_agents_list_has_each_agents_own_heaps_and_adding_twice_changes_nothing() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.claim(json!({ "agent": "desk" })).await?;

    let first = w.add_own(&h, "laptop").await?;
    let second = w.add_own(&h, "laptop").await?;

    expect_that!(first.body["changed"], eq(true));
    expect_that!(heap_ids(&first.body["heaps"]), elements_are![eq(&h)]);
    expect_that!(second.body["changed"], eq(false));
    let agents = w.agents().await?;
    expect_that!(agents[0]["name"], eq(&json!("desk")));
    expect_that!(agents[0]["heaps"], eq(&json!([])));
    expect_that!(agents[1]["name"], eq(&json!("laptop")));
    expect_that!(heap_ids(&agents[1]["heaps"]), elements_are![eq(&h)]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn adding_a_heap_for_a_new_name_makes_the_agent() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;

    w.add_own(&h, "laptop").await?;

    let agents = w.agents().await?;
    expect_that!(agents.as_array().map(Vec::len), some(eq(1)));
    expect_that!(agents[0]["name"], eq(&json!("laptop")));
    expect_that!(agents[0]["last_claim_at"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn removing_a_heap_another_agent_or_the_default_set_still_has_takes_nothing_back() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    w.add_own(&h, "desk").await?;
    let key = w.send_in(&h, "In the blog").await?;

    let by_agent = w.remove_own(&h, "laptop", false).await?;
    let after_agent = w.item(&h, &key).await?;
    w.write_set(Method::PUT, &h, "").await?;
    let by_default = w.remove_own(&h, "desk", false).await?;
    let after_default = w.item(&h, &key).await?;

    expect_that!(by_agent.body["changed"], eq(true));
    expect_that!(by_agent.body["taken_back"], eq(&json!([])));
    expect_that!(after_agent["turn"], not(eq(&Value::Null)));
    expect_that!(by_default.body["changed"], eq(true));
    expect_that!(after_default["turn"], not(eq(&Value::Null)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn removing_the_only_heap_that_reaches_an_open_turn_previews_then_takes_it_back() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    let key = w.send_in(&h, "In the blog").await?;

    let preview = w.remove_own(&h, "laptop", false).await?;
    let after_preview = w.item(&h, &key).await?;
    let done = w.remove_own(&h, "laptop", true).await?;
    let after_done = w.item(&h, &key).await?;

    expect_that!(preview.body["changed"], eq(false));
    expect_that!(preview.body["taken_back"][0]["key"], eq(&json!(key)));
    expect_that!(after_preview["turn"], not(eq(&Value::Null)));
    expect_that!(done.body["changed"], eq(true));
    expect_that!(done.body["taken_back"][0]["key"], eq(&json!(key)));
    expect_that!(heap_ids(&done.body["heaps"]), is_empty());
    expect_that!(after_done["turn"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn removing_an_agent_previews_then_takes_back_and_a_claim_brings_it_back_empty() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    let key = w.send_in(&h, "In the blog").await?;
    let default_key = w.send_in(&w.heap, "In the default").await?;

    let preview = w.remove_agent("laptop", false).await?;
    let listed_after_preview = w.agents().await?;
    let done = w.remove_agent("laptop", true).await?;
    let listed_after = w.agents().await?;
    let again = w.remove_agent("laptop", true).await?;
    let item = w.item(&h, &key).await?;
    let claimed = w.claimed_key(Some("laptop")).await?;
    let back = w.agents().await?;

    expect_that!(preview.status, eq(StatusCode::OK));
    expect_that!(preview.body["changed"], eq(false));
    expect_that!(preview.body["taken_back"][0]["key"], eq(&json!(key)));
    expect_that!(listed_after_preview.as_array().map(Vec::len), some(eq(1)));
    expect_that!(done.body["changed"], eq(true));
    expect_that!(done.body["heaps"], eq(&json!([])));
    expect_that!(listed_after, eq(&json!([])));
    expect_that!(again.status, eq(StatusCode::NOT_FOUND));
    expect_that!(item["turn"], eq(&Value::Null));
    expect_that!(claimed, some(eq(&default_key)));
    expect_that!(back[0]["name"], eq(&json!("laptop")));
    expect_that!(back[0]["heaps"], eq(&json!([])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn removing_an_agent_whose_heaps_are_in_the_default_set_takes_nothing_back() -> Result<()> {
    let w = world().await?;
    w.add_own(&w.heap, "laptop").await?;
    let key = w.send_in(&w.heap, "In the default").await?;

    let removed = w.remove_agent("laptop", false).await?;

    expect_that!(removed.body["changed"], eq(true));
    expect_that!(removed.body["taken_back"], eq(&json!([])));
    expect_that!(w.item(&w.heap, &key).await?["turn"], not(eq(&Value::Null)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_write_naming_a_removed_agent_brings_it_back() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    w.remove_agent("laptop", false).await?;

    let added = w.add_own(&h, "laptop").await?;

    expect_that!(added.body["changed"], eq(true));
    expect_that!(w.agents().await?.as_array().map(Vec::len), some(eq(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn taking_a_heap_out_for_a_removed_agent_is_not_found() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    w.remove_agent("laptop", false).await?;

    let removed = w.remove_own(&h, "laptop", false).await?;

    expect_that!(removed.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unknown_agent_is_not_found_and_a_bad_name_is_refused() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;

    let agent = w.remove_agent("nobody", false).await?;
    let own = w.remove_own(&h, "nobody", false).await?;
    let bad = w.add_own(&h, &"x".repeat(65)).await?;

    expect_that!(agent.status, eq(StatusCode::NOT_FOUND));
    expect_that!(own.status, eq(StatusCode::NOT_FOUND));
    expect_that!(bad.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(bad.body["code"], eq(&json!("invalid_fields")));
    expect_that!(bad.body["field"], eq(&json!("agent")));
    Ok(())
}

/// A run claimed by `agent` makes a heap from its note, and the heap's ID.
async fn heap_made_in_a_run(w: &World, agent: Option<&str>) -> Result<String> {
    let note = w
        .app
        .new_item(&w.session, &w.heap, json!({ "title": "A move", "description": "Why" }))
        .await?;
    let key = note["key"].as_str().context("no key")?;
    w.app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.app.heap_url(&w.heap).await?),
            Some(&w.session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    let claimed = w
        .claim(agent.map_or_else(|| json!({}), |name| json!({ "agent": name })))
        .await?;
    let run = claimed.body["run"]["id"].as_str().context("no run")?.to_owned();
    let heaps = w
        .app
        .send(Method::GET, "/api/v1/me/agent-heaps", Some(&w.session), None)
        .await?;
    let team = heaps.body["heaps"][0]["team_slug"]
        .as_str()
        .context("no team")?
        .to_owned();
    let made = w
        .app
        .send_with(
            Method::POST,
            &format!("/api/v1/teams/{team}/heaps"),
            Some(&w.session),
            Some(json!({ "name": "Blog move", "context": "A move.", "origin_id": note["id"] })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;
    anyhow::ensure!(made.status == StatusCode::CREATED, "make heap failed: {}", made.body);
    Ok(made.body["id"].as_str().context("no id")?.to_owned())
}

async fn default_heaps(w: &World) -> Result<Value> {
    let heaps = w
        .app
        .send(Method::GET, "/api/v1/me/agent-heaps", Some(&w.session), None)
        .await?;
    Ok(heaps.body["heaps"].clone())
}

#[gtest]
#[tokio::test]
async fn a_heap_a_run_makes_joins_its_agents_own_heaps_when_it_has_some() -> Result<()> {
    let w = world().await?;
    let own = w.make_heap("Blog").await?;
    w.add_own(&own, "laptop").await?;
    let note = w
        .app
        .new_item(&w.session, &own, json!({ "title": "A move", "description": "Why" }))
        .await?;
    let key = note["key"].as_str().context("no key")?;
    w.app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", w.app.heap_url(&own).await?),
            Some(&w.session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    let claimed = w.claim(json!({ "agent": "laptop" })).await?;
    let run = claimed.body["run"]["id"].as_str().context("no run")?.to_owned();
    let heaps = default_heaps(&w).await?;
    let team = heaps[0]["team_slug"].as_str().context("no team")?.to_owned();

    let made = w
        .app
        .send_with(
            Method::POST,
            &format!("/api/v1/teams/{team}/heaps"),
            Some(&w.session),
            Some(json!({ "name": "Blog move", "context": "A move.", "origin_id": note["id"] })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;

    let made_id = made.body["id"].as_str().context("no id")?.to_owned();
    let agents = w.agents().await?;
    expect_that!(
        heap_ids(&agents[0]["heaps"]),
        unordered_elements_are![eq(&own), eq(&made_id)]
    );
    expect_that!(heap_ids(&default_heaps(&w).await?), elements_are![eq(&w.heap)]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_a_run_makes_joins_the_default_set_without_an_agent_or_own_heaps() -> Result<()> {
    for agent in [None, Some("laptop")] {
        let w = world().await?;

        let made = heap_made_in_a_run(&w, agent).await?;

        expect_that!(
            heap_ids(&default_heaps(&w).await?),
            unordered_elements_are![eq(&w.heap), eq(&made)]
        );
        for listed in w.agents().await?.as_array().into_iter().flatten() {
            expect_that!(listed["heaps"], eq(&json!([])));
        }
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_own_heap_write_is_audited_with_the_agent_in_the_personal_team() -> Result<()> {
    let w = world().await?;
    let h = w.make_heap("Blog").await?;
    w.add_own(&h, "laptop").await?;
    let me = w.app.send(Method::GET, "/api/v1/me", Some(&w.session), None).await?;
    let user = me.body["user"]["id"].as_str().context("no user")?.to_owned();
    w.remove_agent("laptop", true).await?;

    let entries = w.app.audit_entries(&user).await?;

    expect_that!(
        entries
            .iter()
            .filter(|(action, diff)| action == "agent_heap_added" && diff["agent"] == json!("laptop"))
            .count(),
        eq(1)
    );
    expect_that!(
        entries
            .iter()
            .filter(|(action, diff)| action == "agent_heap_removed" && diff["agent"] == json!("laptop"))
            .count(),
        eq(1)
    );
    expect_that!(
        entries
            .iter()
            .filter(|(action, diff)| action == "agent_removed" && diff == &json!({ "agent": "laptop" }))
            .count(),
        eq(1)
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_person_has_at_most_fifty_live_agents_and_naming_an_existing_one_still_works() -> Result<()> {
    // Arrange
    let w = world().await?;
    for n in 0..50 {
        let added = w.add_own(&w.heap, &format!("host-{n}")).await?;
        anyhow::ensure!(added.status == StatusCode::OK, "add failed: {}", added.body);
    }

    // Act
    let new_by_add = w.add_own(&w.heap, "one-more").await?;
    let new_by_claim = w.claim(json!({ "agent": "one-more" })).await?;
    let existing_by_claim = w.claim(json!({ "agent": "host-0" })).await?;
    let without_name = w.claim(json!({})).await?;
    let removed = w.remove_agent("host-1", true).await?;
    let after_removing = w.claim(json!({ "agent": "one-more" })).await?;
    let revived = w.claim(json!({ "agent": "host-1" })).await?;

    // Assert
    expect_that!(new_by_add.status, eq(StatusCode::CONFLICT));
    expect_that!(new_by_add.body["code"], eq(&json!("too_many_agents")));
    expect_that!(new_by_claim.status, eq(StatusCode::CONFLICT));
    expect_that!(new_by_claim.body["code"], eq(&json!("too_many_agents")));
    expect_that!(existing_by_claim.status.is_success(), eq(true));
    expect_that!(without_name.status.is_success(), eq(true));
    expect_that!(removed.status, eq(StatusCode::OK));
    expect_that!(after_removing.status.is_success(), eq(true));
    expect_that!(revived.status, eq(StatusCode::CONFLICT));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_agent_with_no_limited_run_has_no_last_limit() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    w.claim(json!({ "agent": "laptop" })).await?;

    let agents = w.agents().await?;

    expect_that!(agents[0]["last_limit"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_later_limited_run_of_an_agent_is_shown_and_another_agents_is_not() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    w.limited_run(
        "laptop",
        json!({ "limit_resets_at": 1_000, "limit_window": "five_hour" }),
    )
    .await?;
    w.app.clock.advance(Duration::from_minutes(5));
    let second_at = w.app.services.now().as_millis();
    let key = w
        .limited_run(
            "laptop",
            json!({ "limit_resets_at": 2_000, "limit_window": " weekly " }),
        )
        .await?;
    w.app.clock.advance(Duration::from_minutes(5));
    w.limited_run("desk", json!({ "limit_resets_at": 3_000, "limit_window": "five_hour" }))
        .await?;

    let agents = w.agents().await?;

    // Agents come by name: desk, then laptop.
    expect_that!(agents[1]["name"], eq(&json!("laptop")));
    expect_that!(agents[1]["last_limit"]["at"], eq(&json!(second_at)));
    expect_that!(agents[1]["last_limit"]["resets_at"], eq(&json!(2_000)));
    expect_that!(agents[1]["last_limit"]["window"], eq(&json!("weekly")));
    expect_that!(agents[1]["last_limit"]["item"]["key"], eq(&json!(key)));
    expect_that!(agents[1]["last_limit"]["item"]["title"], eq(&json!("First")));
    expect_that!(agents[0]["last_limit"]["resets_at"], eq(&json!(3_000)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_limited_run_that_said_nothing_about_the_limit_shows_with_nulls() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    w.limited_run("laptop", json!({})).await?;

    let agents = w.agents().await?;

    expect_that!(agents[0]["last_limit"]["resets_at"], eq(&Value::Null));
    expect_that!(agents[0]["last_limit"]["window"], eq(&Value::Null));
    expect_that!(agents[0]["last_limit"]["item"]["title"], eq(&json!("First")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_limit_fields_are_ignored_for_a_run_that_does_not_end_as_limited() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    let claimed = w.claim(json!({ "agent": "laptop" })).await?;
    let run = claimed.body["run"]["id"].as_str().context("no run")?;

    let finished = w
        .app
        .send(
            Method::POST,
            &format!("/api/v1/work/runs/{run}/finish"),
            Some(&w.session),
            Some(json!({ "failure": "crashed", "limit_resets_at": 1_000, "limit_window": "five_hour" })),
        )
        .await?;

    expect_that!(finished.status, eq(StatusCode::OK));
    expect_that!(w.agents().await?[0]["last_limit"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_limited_run_shows_its_item_with_its_heap_and_no_item_once_the_caller_left_the_team() -> Result<()> {
    // Arrange: a member of another person's team whose agent hit the limit on an item there.
    let w = world().await?;
    let (grace, _) = w.app.register("grace@example.test").await?;
    let (team, shared) = w.app.shared_heap(&grace).await?;
    let me = w.app.send(Method::GET, "/api/v1/me", Some(&w.session), None).await?;
    let ada_id = me.body["user"]["id"].as_str().context("no user")?.to_owned();
    w.app.add_member(&team, &ada_id, Role::Member).await?;
    w.app.accept_heap(&w.session, &shared).await?;
    let key = w.send_in(&shared, "Shared work").await?;
    w.limited_run(
        "laptop",
        json!({ "limit_resets_at": 1_000, "limit_window": "five_hour" }),
    )
    .await?;
    let before = w.agents().await?;

    // Act
    let left = w
        .app
        .send(
            Method::POST,
            &format!("{}/leave", w.app.team_url(&team).await?),
            Some(&w.session),
            None,
        )
        .await?;
    let after = w.agents().await?;

    // Assert
    expect_that!(before[0]["last_limit"]["item"]["key"], eq(&json!(key)));
    expect_that!(before[0]["last_limit"]["heap"]["id"], eq(&json!(shared)));
    expect_that!(left.status, eq(StatusCode::NO_CONTENT));
    let limit = &after[0]["last_limit"];
    expect_that!(limit["item"], eq(&Value::Null));
    expect_that!(limit["heap"], eq(&Value::Null));
    expect_that!(limit["at"], eq(&before[0]["last_limit"]["at"]));
    expect_that!(limit["resets_at"], eq(&json!(1_000)));
    expect_that!(limit["window"], eq(&json!("five_hour")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_limit_whose_reset_is_ahead_holds_the_agent_and_says_until_when() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    // The clock starts at 13:00 in Berlin, the tests' timezone; the limit resets at 16:00.
    let resets_at = common::START + Duration::from_hours(3).as_millis();
    w.limited_run(
        "laptop",
        json!({ "limit_resets_at": resets_at, "limit_window": "five_hour" }),
    )
    .await?;

    let held = w.agents().await?;
    w.app.clock.advance(Duration::from_hours(4));
    let after = w.agents().await?;

    expect_that!(held[0]["last_limit"]["held"], eq(&json!(true)));
    expect_that!(held[0]["last_limit"]["resets_label"], eq(&json!("16:00")));
    expect_that!(held[0]["last_limit"]["window_label"], eq(&json!("5-hour usage limit")));
    expect_that!(held[0]["last_limit"]["ago_label"], eq(&json!("today")));
    expect_that!(held[0]["last_limit"]["at_label"], eq(&json!("today at 13:00")));
    expect_that!(after[0]["last_limit"]["held"], eq(&json!(false)));
    expect_that!(after[0]["last_limit"]["resets_label"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_limit_with_no_reset_time_does_not_hold_the_agent() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    w.limited_run("laptop", json!({})).await?;

    let agents = w.agents().await?;

    expect_that!(agents[0]["last_limit"]["held"], eq(&json!(false)));
    expect_that!(agents[0]["last_limit"]["resets_label"], eq(&Value::Null));
    expect_that!(agents[0]["last_limit"]["window_label"], eq(&json!("usage limit")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_claim_after_the_limited_run_ends_the_hold_before_the_reset() -> Result<()> {
    let w = world().await?;
    w.send_note("First").await?;
    let resets_at = common::START + Duration::from_hours(3).as_millis();
    w.limited_run(
        "laptop",
        json!({ "limit_resets_at": resets_at, "limit_window": "five_hour" }),
    )
    .await?;
    w.app.clock.advance(Duration::from_minutes(5));

    w.claimed_key(Some("laptop")).await?;
    let agents = w.agents().await?;

    expect_that!(agents[0]["last_limit"]["held"], eq(&json!(false)));
    expect_that!(agents[0]["last_limit"]["resets_label"], eq(&Value::Null));
    Ok(())
}
