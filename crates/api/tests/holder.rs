//! Whose agent has an item: `holder` on every item, the item's `turns` with who held and ended each, and Waiting for me
//! and the agents' queue leaving out items another person holds.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

/// Ada and Ben in one shared team with one heap, which is among both their agent heaps.
struct World {
    app: TestApp,
    ada: String,
    ben: String,
    ada_id: String,
    ben_id: String,
    heap: String,
    /// `team/heap` by slug, as the queue names it.
    heap_ref: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (ada, _) = app.register("ada@example.test").await?;
    let (ben, _) = app.register("ben@example.test").await?;
    let (team, heap) = app.shared_heap(&ada).await?;
    let ada_id = user_id(&app, &ada).await?;
    let ben_id = user_id(&app, &ben).await?;
    app.add_member(&team, &ben_id, Role::Member).await?;
    for session in [&ada, &ben] {
        let accepted = app.accept_heap(session, &heap).await?;
        anyhow::ensure!(accepted.status == StatusCode::OK, "accept failed: {}", accepted.body);
    }
    let url = app.heap_url(&heap).await?;
    let heap_ref = url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    Ok(World {
        app,
        ada,
        ben,
        ada_id,
        ben_id,
        heap,
        heap_ref,
    })
}

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("no user id")?.to_owned())
}

impl World {
    async fn item_path(&self, key: &str) -> Result<String> {
        Ok(format!("{}/items/{key}", self.app.heap_url(&self.heap).await?))
    }

    async fn add(&self, title: &str) -> Result<String> {
        let item = self
            .app
            .new_item(&self.ada, &self.heap, json!({ "title": title, "description": "Why" }))
            .await?;
        Ok(item["key"].as_str().context("no key")?.to_owned())
    }

    /// Ada sends the item.
    async fn send(&self, key: &str) -> Result<()> {
        let sent = self
            .app
            .send(
                Method::POST,
                &format!("{}/turn", self.item_path(key).await?),
                Some(&self.ada),
                Some(json!({ "reach": "one" })),
            )
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(())
    }

    async fn take_back(&self, session: &str, key: &str) -> Result<()> {
        let taken = self
            .app
            .send(
                Method::DELETE,
                &format!("{}/turn", self.item_path(key).await?),
                Some(session),
                None,
            )
            .await?;
        anyhow::ensure!(taken.status == StatusCode::OK, "take back failed: {}", taken.body);
        Ok(())
    }

    async fn get(&self, session: &str, key: &str) -> Result<Value> {
        let path = self.item_path(key).await?;
        Ok(self.app.send(Method::GET, &path, Some(session), None).await?.body)
    }

    /// The item with `key` as the heap's list shows it to `session`.
    async fn listed(&self, session: &str, key: &str) -> Result<Value> {
        let listed = self
            .app
            .send(
                Method::GET,
                &format!("{}/items", self.app.heap_url(&self.heap).await?),
                Some(session),
                None,
            )
            .await?;
        ["pinned", "ranked", "blocked"]
            .iter()
            .filter_map(|group| listed.body[group].as_array())
            .flatten()
            .find(|row| row["item"]["key"] == json!(key))
            .map(|row| row["item"].clone())
            .context("the item isn't listed")
    }

    async fn waiting(&self, session: &str) -> Result<Value> {
        let waiting = self
            .app
            .send(Method::GET, "/api/v1/me/waiting", Some(session), None)
            .await?;
        anyhow::ensure!(waiting.status == StatusCode::OK, "waiting failed: {}", waiting.body);
        Ok(waiting.body)
    }

    async fn next(&self, session: &str) -> Result<TestResponse> {
        self.app
            .send(
                Method::GET,
                &format!("/api/v1/work/next?heaps={}", self.heap_ref),
                Some(session),
                None,
            )
            .await
    }

    /// Ada's agent claims the item and asks a question on it in its run.
    async fn ask_in_ada_run(&self, key: &str) -> Result<()> {
        let claimed = self
            .app
            .send(
                Method::POST,
                "/api/v1/work/runs",
                Some(&self.ada),
                Some(json!({ "heaps": [self.heap_ref] })),
            )
            .await?;
        anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
        let run = claimed.body["run"]["id"].as_str().context("no run")?;
        let asked = self
            .app
            .send_with(
                Method::POST,
                &format!("{}/questions", self.item_path(key).await?),
                Some(&self.ada),
                Some(json!({ "kind": "question", "text": "Which one?" })),
                &[CSRF, ("upheap-run", run)],
            )
            .await?;
        anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
        Ok(())
    }
}

#[gtest]
#[tokio::test]
async fn everyone_sees_whose_agent_has_an_item_and_an_unsent_item_has_no_holder() -> Result<()> {
    // Arrange
    let w = world().await?;
    let sent = w.add("Rotate the certs").await?;
    let unsent = w.add("Water the plants").await?;
    w.send(&sent).await?;

    // Act
    let read = w.get(&w.ben, &sent).await?;
    let listed = w.listed(&w.ben, &sent).await?;
    let unsent_read = w.get(&w.ben, &unsent).await?;
    let unsent_listed = w.listed(&w.ben, &unsent).await?;

    // Assert
    for item in [&read, &listed] {
        expect_that!(item["holder"]["id"], eq(&json!(w.ada_id)));
        expect_that!(item["holder"]["display_name"], eq(&json!("Tester")));
    }
    expect_that!(read["holder"], eq(&read["turn"]["opened_by"]));
    expect_that!(unsent_read["holder"], eq(&Value::Null));
    expect_that!(unsent_listed["holder"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_lists_its_ended_turns_with_who_held_and_who_ended_each() -> Result<()> {
    // Arrange: Ada sends the item and Ben takes it back.
    let w = world().await?;
    let key = w.add("Rotate the certs").await?;
    w.send(&key).await?;
    w.take_back(&w.ben, &key).await?;

    // Act
    let by_ada = w.get(&w.ada, &key).await?;
    let by_ben = w.get(&w.ben, &key).await?;
    let listed = w.listed(&w.ada, &key).await?;

    // Assert
    for read in [&by_ada, &by_ben] {
        let turns = read["turns"].as_array().context("no turns")?;
        expect_that!(turns.len(), eq(1));
        expect_that!(turns[0]["held_by"]["id"], eq(&json!(w.ada_id)));
        expect_that!(turns[0]["end"], eq("taken_back"));
        expect_that!(turns[0]["ended_by"]["id"], eq(&json!(w.ben_id)));
        expect_that!(turns[0]["opened_label"].as_str(), some(not(eq(""))));
        expect_that!(turns[0]["ended_label"].as_str(), some(not(eq(""))));
        expect_that!(turns[0]["ended_at"].as_i64(), some(anything()));
    }
    expect_that!(by_ada["holder"], eq(&Value::Null));
    expect_that!(listed["turns"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_question_on_an_item_waits_only_for_the_person_whose_agent_asked() -> Result<()> {
    // Arrange: Ada sends the item, her agent claims it and asks a question.
    let w = world().await?;
    let key = w.add("Rotate the certs").await?;
    w.send(&key).await?;
    w.ask_in_ada_run(&key).await?;

    // Act
    let ada_waiting = w.waiting(&w.ada).await?;
    let ben_waiting = w.waiting(&w.ben).await?;
    let ada_item = w.get(&w.ada, &key).await?;
    let ben_item = w.get(&w.ben, &key).await?;
    let ben_listed = w.listed(&w.ben, &key).await?;
    let ada_next = w.next(&w.ada).await?;
    let ben_next = w.next(&w.ben).await?;

    // Assert
    expect_that!(ada_waiting["count"], eq(&json!(1)));
    expect_that!(ada_waiting["rows"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(ben_waiting["count"], eq(&json!(0)));
    expect_that!(ben_waiting["rows"].as_array().map(Vec::len), some(eq(0)));
    expect_that!(ada_item["waits_for_you"], eq(true));
    expect_that!(ben_item["waits_for_you"], eq(false));
    expect_that!(ben_listed["waits_for_you"], eq(false));
    // The item is Ada's agent's either way.
    expect_that!(ben_item["agent_state"], eq("waits"));
    expect_that!(ada_next.body["waiting_count"], eq(&json!(1)));
    expect_that!(ben_next.body["waiting_count"], eq(&json!(0)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_question_on_a_task_split_from_a_held_note_waits_only_for_the_note_s_holder_in_the_queue_too() -> Result<()> {
    // Arrange: Ben splits a task from Ada's note and asks a question on it, then Ada sends the note.
    let w = world().await?;
    let note = w.add("Certs are a mess").await?;
    let note_id = w.get(&w.ada, &note).await?["id"].clone();
    let made = w
        .app
        .send(
            Method::POST,
            &format!("{}/items", w.app.heap_url(&w.heap).await?),
            Some(&w.ben),
            Some(json!({
                "title": "Rotate the certs", "need": "expected", "kind": "task",
                "origin": { "item_id": note_id, "age": "keep" },
            })),
        )
        .await?;
    anyhow::ensure!(made.status == StatusCode::CREATED, "split failed: {}", made.body);
    let task = made.body["key"].as_str().context("no key")?.to_owned();
    let asked = w
        .app
        .send(
            Method::POST,
            &format!("{}/questions", w.item_path(&task).await?),
            Some(&w.ben),
            Some(json!({ "kind": "question", "text": "Which CA?" })),
        )
        .await?;
    anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
    w.send(&note).await?;

    // Act
    let ada_next = w.next(&w.ada).await?;
    let ben_next = w.next(&w.ben).await?;

    // Assert
    expect_that!(ada_next.body["waiting_count"], eq(&json!(1)), "{}", ada_next.body);
    expect_that!(ben_next.body["waiting_count"], eq(&json!(0)), "{}", ben_next.body);
    Ok(())
}
