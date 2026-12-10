//! The review of a run that ended: when it starts, what it may add in the run's name, how it finishes.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::{Value, json};

/// A user with an item (`held`, a key) in their personal heap, and a run on it that has ended as failed.
struct Scene {
    app: TestApp,
    session: String,
    heap: String,
    held: String,
    run: String,
}

async fn scene() -> Result<Scene> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    let held = app.new_item(&session, &heap, json!({ "title": "Held" })).await?;
    let held = held["key"].as_str().context("no key")?.to_owned();
    let path = format!("{}/items/{held}/turn", app.heap_url(&heap).await?);
    let sent = app
        .send(Method::POST, &path, Some(&session), Some(json!({ "reach": "one" })))
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let heap_ref = app
        .heap_url(&heap)
        .await?
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&session),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    let run = claimed.body["run"]["id"].as_str().context("no run")?.to_owned();
    Ok(Scene {
        app,
        session,
        heap,
        held,
        run,
    })
}

impl Scene {
    /// Ends the run, as the loop does when the agent tool exits.
    async fn end_run(&self) -> Result<()> {
        let finished = self
            .post(&self.run_path("finish"), Some(json!({ "failure": "Gave up" })), &[])
            .await?;
        anyhow::ensure!(finished.status == StatusCode::OK, "finish failed: {}", finished.body);
        Ok(())
    }

    /// A scene whose run has ended and whose review has started.
    async fn reviewing() -> Result<Self> {
        let s = scene().await?;
        s.end_run().await?;
        let started = s.start_review().await?;
        anyhow::ensure!(started.status == StatusCode::OK, "start failed: {}", started.body);
        Ok(s)
    }

    fn run_path(&self, verb: &str) -> String {
        format!("/api/v1/work/runs/{}/{verb}", self.run)
    }

    async fn post(&self, path: &str, body: Option<Value>, headers: &[(&str, &str)]) -> Result<TestResponse> {
        let mut all = vec![CSRF];
        all.extend_from_slice(headers);
        self.app
            .send_with(Method::POST, path, Some(&self.session), body, &all)
            .await
    }

    async fn start_review(&self) -> Result<TestResponse> {
        self.post(&self.run_path("review"), None, &[]).await
    }

    async fn finish_review(&self, body: Value) -> Result<TestResponse> {
        self.post(&self.run_path("review/finish"), Some(body), &[]).await
    }

    /// An add in the review.
    async fn add(&self, mut body: Value) -> Result<TestResponse> {
        if let Value::Object(fields) = &mut body {
            fields.entry("need").or_insert_with(|| Value::from("expected"));
            fields
                .entry("description")
                .or_insert_with(|| Value::from("Found while working"));
        }
        let path = format!("{}/items", self.app.heap_url(&self.heap).await?);
        self.post(&path, Some(body), &[("upheap-review", &self.run)]).await
    }
}

fn code(response: &TestResponse) -> Option<&str> {
    response.body["code"].as_str()
}

#[gtest]
#[tokio::test]
async fn a_run_that_ended_is_reviewed_an_item_is_added_in_its_name_and_the_review_finishes() -> Result<()> {
    // Arrange
    let s = scene().await?;
    s.end_run().await?;

    // Act
    let started = s.start_review().await?;
    let added = s.add(json!({ "title": "Rotate the certs" })).await?;
    let finished = s
        .finish_review(json!({
            "cost_usd": 0.25,
            "model": "opus",
            "links": ["https://example.test/pull/1"],
        }))
        .await?;

    // Assert
    expect_that!(started.status, eq(StatusCode::OK));
    expect_that!(started.body["review"]["started_at"].is_i64(), eq(true));
    expect_that!(started.body["review"]["ended_at"], eq(&Value::Null));
    expect_that!(added.status, eq(StatusCode::CREATED));
    expect_that!(added.body["added_in_run"], eq(&json!(true)));
    expect_that!(added.body["origin"]["key"], eq(&json!(s.held)));
    expect_that!(added.body["turn"], eq(&Value::Null));
    let id = added.body["id"].as_str().context("id")?;
    let runs = s.app.audit_runs(id).await?;
    expect_that!(runs, eq(&vec![("item_created".to_owned(), Some(s.run.clone()))]));
    expect_that!(finished.status, eq(StatusCode::OK));
    let review = &finished.body["review"];
    expect_that!(review["ended_at"].is_i64(), eq(true));
    expect_that!(review["cost_usd"], eq(&json!(0.25)));
    expect_that!(review["model"], eq(&json!("opus")));
    expect_that!(review["links"], eq(&json!(["https://example.test/pull/1"])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_items_run_shows_its_review_and_the_items_cost_counts_it() -> Result<()> {
    // Arrange: a run that cost 0.5 and ended, and a review of it that cost 0.09 and left a link.
    let s = scene().await?;
    let ended = s
        .post(
            &s.run_path("finish"),
            Some(json!({ "failure": "Gave up", "cost_usd": 0.5 })),
            &[],
        )
        .await?;
    anyhow::ensure!(ended.status == StatusCode::OK, "finish failed: {}", ended.body);
    let started = s.start_review().await?;
    anyhow::ensure!(started.status == StatusCode::OK, "start failed: {}", started.body);
    let url = format!("{}/items/{}", s.app.heap_url(&s.heap).await?, s.held);
    let running = s.app.send(Method::GET, &url, Some(&s.session), None).await?;
    s.finish_review(json!({
        "cost_usd": 0.09,
        "model": "sonnet",
        "links": ["https://example.test/pull/2"],
    }))
    .await?;

    // Act
    let item = s.app.send(Method::GET, &url, Some(&s.session), None).await?;

    // Assert
    expect_that!(item.status, eq(StatusCode::OK));
    let review = &item.body["runs"][0]["review"];
    expect_that!(review["cost_usd"], eq(&json!(0.09)));
    expect_that!(review["model"], eq(&json!("sonnet")));
    expect_that!(review["links"], eq(&json!(["https://example.test/pull/2"])));
    expect_that!(review["ended_at"].is_i64(), eq(true));
    expect_that!(
        item.body["runs_cost_usd"].as_f64().map(|cost| (cost * 100.0).round()),
        some(eq(59.0))
    );
    expect_that!(running.status, eq(StatusCode::OK));
    expect_that!(running.body["runs"][0]["review"]["ended_at"], eq(&Value::Null));
    expect_that!(running.body["runs_cost_usd"], eq(&json!(0.5)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_review_starts_only_on_a_run_that_ended_within_the_hour_once_and_for_its_user() -> Result<()> {
    // Arrange
    let live = scene().await?;
    let late = scene().await?;
    late.end_run().await?;
    late.app.clock.advance(Duration::from_minutes(61));
    let twice = Scene::reviewing().await?;
    let other = scene().await?;
    other.end_run().await?;
    let (stranger, _) = other.app.register("bob@example.test").await?;

    // Act
    let not_ended = live.start_review().await?;
    let too_late = late.start_review().await?;
    let second = twice.start_review().await?;
    let not_theirs = other
        .app
        .send_with(Method::POST, &other.run_path("review"), Some(&stranger), None, &[CSRF])
        .await?;
    let in_run = other
        .post(&other.run_path("review"), None, &[("upheap-run", &other.run)])
        .await?;

    // Assert
    expect_that!(not_ended.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&not_ended), some(eq("run_not_ended")));
    expect_that!(too_late.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&too_late), some(eq("review_too_late")));
    expect_that!(second.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&second), some(eq("review_started")));
    expect_that!(not_theirs.status, eq(StatusCode::NOT_FOUND));
    expect_that!(in_run.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&in_run), some(eq("run_forbidden")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn under_the_review_header_a_write_outside_the_list_is_refused() -> Result<()> {
    // Arrange
    let s = Scene::reviewing().await?;
    let comments = format!("{}/items/{}/comments", s.app.heap_url(&s.heap).await?, s.held);

    // Act
    let comment = s
        .post(
            &comments,
            Some(json!({ "body": "Hello" })),
            &[("upheap-review", &s.run)],
        )
        .await?;
    let finish = s
        .post(
            &s.run_path("review/finish"),
            Some(json!({})),
            &[("upheap-review", &s.run)],
        )
        .await?;

    // Assert
    expect_that!(comment.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&comment), some(eq("run_forbidden")));
    expect_that!(finish.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&finish), some(eq("run_forbidden")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_add_is_refused_after_thirty_minutes_and_after_the_review_finished() -> Result<()> {
    // Arrange
    let lapsed = Scene::reviewing().await?;
    lapsed.app.clock.advance(Duration::from_minutes(30));
    let finished = Scene::reviewing().await?;
    finished.finish_review(json!({})).await?;

    // Act
    let at_thirty = lapsed.add(json!({ "title": "Late" })).await?;
    let after_finish = finished.add(json!({ "title": "After" })).await?;
    let recorded = lapsed.finish_review(json!({ "cost_usd": 1.5 })).await?;

    // Assert
    expect_that!(at_thirty.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&at_thirty), some(eq("review_over")));
    expect_that!(after_finish.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&after_finish), some(eq("review_over")));
    expect_that!(recorded.status, eq(StatusCode::OK));
    expect_that!(recorded.body["review"]["cost_usd"], eq(&json!(1.5)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_review_adds_no_reminder_no_item_without_context_and_no_need_above_its_runs_item() -> Result<()> {
    // Arrange
    let s = Scene::reviewing().await?;

    // Act
    let reminder = s
        .add(json!({ "title": "Remind", "kind": "reminder", "due": { "date": "2030-01-01", "firm": true } }))
        .await?;
    let no_context = s
        .app
        .send_with(
            Method::POST,
            &format!("{}/items", s.app.heap_url(&s.heap).await?),
            Some(&s.session),
            Some(json!({ "title": "Bare", "need": "expected" })),
            &[CSRF, ("upheap-review", &s.run)],
        )
        .await?;
    let critical = s.add(json!({ "title": "Urgent", "need": "critical" })).await?;

    // Assert
    expect_that!(reminder.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&reminder), some(eq("run_add_reminder")));
    expect_that!(no_context.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&no_context), some(eq("run_add_needs_context")));
    expect_that!(critical.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&critical), some(eq("review_need_above_run_item")));
    expect_that!(critical.body["highest"], eq(&json!("expected")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_review_finishes_with_up_to_three_https_links() -> Result<()> {
    // Arrange
    let s = Scene::reviewing().await?;

    // Act
    let four = s
        .finish_review(
            json!({ "links": ["https://a.test/1", "https://a.test/2", "https://a.test/3", "https://a.test/4"] }),
        )
        .await?;
    let plain = s.finish_review(json!({ "links": ["http://a.test/1"] })).await?;

    // Assert
    expect_that!(four.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(code(&four), some(eq("invalid_fields")));
    expect_that!(four.body["field"], eq(&json!("links")));
    expect_that!(plain.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(plain.body["field"], eq(&json!("links")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn finishing_a_review_that_is_not_started_or_is_finished_is_over() -> Result<()> {
    // Arrange
    let s = scene().await?;
    s.end_run().await?;

    // Act
    let unstarted = s.finish_review(json!({})).await?;
    s.start_review().await?;
    s.finish_review(json!({})).await?;
    let twice = s.finish_review(json!({})).await?;

    // Assert
    expect_that!(code(&unstarted), some(eq("review_over")));
    expect_that!(code(&twice), some(eq("review_over")));
    Ok(())
}
