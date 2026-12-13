//! A heap holds a bounded number of items that aren't closed, reminders to come counted: adding, reopening and
//! moving an item into a full heap is refused with `heap_full`. The tests cap a heap at 3.

mod common;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

const CAP: usize = 3;

struct World {
    app: TestApp,
    session: String,
    heap: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start_with_max_open_items(CAP).await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    Ok(World { app, session, heap })
}

fn id(body: &Value) -> &str {
    body["id"].as_str().unwrap_or_default()
}

fn code(response: &TestResponse) -> Option<&str> {
    response.body["code"].as_str()
}

impl World {
    async fn add(&self, heap: &str, title: &str) -> Result<TestResponse> {
        self.app
            .create_item(&self.session, heap, json!({ "title": title }))
            .await
    }

    /// Fills `heap` to the cap: two notes and a reminder that hasn't arrived. Returns the first note.
    async fn fill(&self, heap: &str) -> Result<Value> {
        let first = self
            .app
            .new_item(&self.session, heap, json!({ "title": "One" }))
            .await?;
        self.app
            .new_item(&self.session, heap, json!({ "title": "Two" }))
            .await?;
        self.app
            .new_item(
                &self.session,
                heap,
                json!({ "title": "Later", "kind": "reminder", "due": { "date": "2999-01-01", "firm": false } }),
            )
            .await?;
        Ok(first)
    }

    async fn close(&self, item: &Value) -> Result<()> {
        let url = self.app.item_url(id(item)).await?;
        let closed = self
            .app
            .send_with(
                Method::PATCH,
                &url,
                Some(&self.session),
                Some(json!({ "state": "done" })),
                &[CSRF, ("if-match", &item["version"].to_string())],
            )
            .await?;
        anyhow::ensure!(closed.status == StatusCode::OK, "close failed: {}", closed.body);
        Ok(())
    }

    async fn reopen(&self, item: &Value) -> Result<TestResponse> {
        let url = self.app.item_url(id(item)).await?;
        let current = self.app.send(Method::GET, &url, Some(&self.session), None).await?;
        self.app
            .send_with(
                Method::POST,
                &format!("{url}/reopen"),
                Some(&self.session),
                None,
                &[CSRF, ("if-match", &current.body["version"].to_string())],
            )
            .await
    }

    async fn move_to(&self, item: &Value, heap: &str) -> Result<TestResponse> {
        let url = self.app.item_url(id(item)).await?;
        let current = self.app.send(Method::GET, &url, Some(&self.session), None).await?;
        self.app
            .send_with(
                Method::POST,
                &format!("{url}/move"),
                Some(&self.session),
                Some(json!({ "heap_id": heap })),
                &[CSRF, ("if-match", &current.body["version"].to_string())],
            )
            .await
    }
}

#[gtest]
#[tokio::test]
async fn adding_to_a_full_heap_is_refused_until_an_item_closes() -> Result<()> {
    // Arrange
    let w = world().await?;
    let first = w.fill(&w.heap).await?;

    // Act
    let refused = w.add(&w.heap, "Four").await?;
    w.close(&first).await?;
    let allowed = w.add(&w.heap, "Four").await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("heap_full")));
    expect_that!(allowed.status, eq(StatusCode::CREATED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn reopening_into_a_full_heap_is_refused() -> Result<()> {
    // Arrange
    let w = world().await?;
    let closed = w.app.new_item(&w.session, &w.heap, json!({ "title": "Old" })).await?;
    w.close(&closed).await?;
    w.fill(&w.heap).await?;

    // Act
    let refused = w.reopen(&closed).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("heap_full")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn moving_into_a_full_heap_is_refused_and_the_item_stays() -> Result<()> {
    // Arrange
    let w = world().await?;
    let target = w.app.child_heap(&w.session, &w.heap, "Full").await?;
    w.fill(&target).await?;
    let item = w.app.new_item(&w.session, &w.heap, json!({ "title": "Mover" })).await?;

    // Act
    let refused = w.move_to(&item, &target).await?;
    let read = w
        .app
        .send(Method::GET, &w.app.item_url(id(&item)).await?, Some(&w.session), None)
        .await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("heap_full")));
    expect_that!(read.body["heap_id"], eq(&json!(w.heap)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn splitting_a_note_in_a_full_heap_is_refused() -> Result<()> {
    // Arrange
    let w = world().await?;
    let note = w.fill(&w.heap).await?;

    // Act
    let refused = w
        .app
        .create_item(
            &w.session,
            &w.heap,
            json!({ "title": "Part", "kind": "task", "origin": { "item_id": id(&note), "age": "keep" } }),
        )
        .await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("heap_full")));
    Ok(())
}
