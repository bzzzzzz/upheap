//! Document reviews: a review of the latest version of one of an item's documents, asked by an agent doing the task
//! and answered with Approve or Request changes.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

/// A user with a personal heap.
struct World {
    app: TestApp,
    session: String,
    heap: String,
    heap_ref: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    let url = app.heap_url(&heap).await?;
    let heap_ref = url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    Ok(World {
        app,
        session,
        heap,
        heap_ref,
    })
}

fn code(response: &TestResponse) -> Option<&str> {
    response.body["code"].as_str()
}

impl World {
    async fn item_path(&self, key: &str) -> Result<String> {
        Ok(format!("{}/items/{key}", self.app.heap_url(&self.heap).await?))
    }

    async fn get(&self, key: &str) -> Result<Value> {
        let fetched = self
            .app
            .send(Method::GET, &self.item_path(key).await?, Some(&self.session), None)
            .await?;
        Ok(fetched.body)
    }

    async fn edit(&self, key: &str, body: Value) -> Result<TestResponse> {
        let version = self.get(key).await?["version"].clone();
        self.app
            .patch(&self.session, &self.item_path(key).await?, &version, body)
            .await
    }

    /// A task with context and `steps` steps, defined, so a turn sent now goes to done. Returns its key.
    async fn defined_task(&self, title: &str, steps: usize) -> Result<String> {
        let item = self
            .app
            .new_item(
                &self.session,
                &self.heap,
                json!({ "title": title, "description": "Why and how" }),
            )
            .await?;
        let key = item["key"].as_str().context("no key")?.to_owned();
        let made = self.edit(&key, json!({ "kind": "task" })).await?;
        anyhow::ensure!(made.status == StatusCode::OK, "to task failed: {}", made.body);
        for n in 1..=steps {
            let step = self
                .app
                .send(
                    Method::POST,
                    &format!("{}/steps", self.item_path(&key).await?),
                    Some(&self.session),
                    Some(json!({ "title": format!("Step {n}") })),
                )
                .await?;
            anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);
        }
        let defined = self.edit(&key, json!({ "stage": "defined" })).await?;
        anyhow::ensure!(defined.status == StatusCode::OK, "stage failed: {}", defined.body);
        Ok(key)
    }

    async fn send_turn(&self, key: &str) -> Result<()> {
        let sent = self
            .app
            .send(
                Method::POST,
                &format!("{}/turn", self.item_path(key).await?),
                Some(&self.session),
                Some(json!({ "reach": "one" })),
            )
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(())
    }

    async fn claimed(&self) -> Result<String> {
        let claimed = self
            .app
            .send(
                Method::POST,
                "/api/v1/work/runs",
                Some(&self.session),
                Some(json!({ "heaps": [self.heap_ref] })),
            )
            .await?;
        anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
        Ok(claimed.body["run"]["id"].as_str().context("no run")?.to_owned())
    }

    async fn in_run(
        &self,
        run: &str,
        method: Method,
        path: &str,
        if_match: Option<&Value>,
        body: Option<Value>,
    ) -> Result<TestResponse> {
        let version = if_match.map(Value::to_string);
        let mut headers = vec![CSRF, ("upheap-run", run)];
        if let Some(version) = &version {
            headers.push(("if-match", version));
        }
        self.app
            .send_with(method, path, Some(&self.session), body, &headers)
            .await
    }

    async fn ask_in_run(&self, run: &str, key: &str, body: Value) -> Result<TestResponse> {
        self.in_run(
            run,
            Method::POST,
            &format!("{}/questions", self.item_path(key).await?),
            None,
            Some(body),
        )
        .await
    }

    /// The person's reply to question `number`, picking `pick`.
    async fn reply(&self, key: &str, number: u64, pick: u32, comment: Option<&str>) -> Result<TestResponse> {
        let item = self.get(key).await?;
        let question = item["questions"]
            .as_array()
            .and_then(|all| all.iter().find(|q| q["number"] == json!(number)))
            .context("no such question")?;
        let mut reply = json!({ "picked": [pick] });
        if let Some(comment) = comment {
            reply["comment"] = json!(comment);
        }
        self.app
            .patch(
                &self.session,
                &format!("{}/questions/{number}", self.item_path(key).await?),
                &question["version"],
                json!({ "reply": reply }),
            )
            .await
    }

    /// A task with a done turn and a live run on it. Returns the key and the run.
    async fn task_in_a_done_run(&self, steps: usize) -> Result<(String, String)> {
        let key = self.defined_task("Paint the fence", steps).await?;
        self.send_turn(&key).await?;
        let run = self.claimed().await?;
        Ok((key, run))
    }
}

impl World {
    /// Publishes a document with `versions` versions on the item. The document is number 1 on a fresh item.
    async fn publish(&self, key: &str, versions: usize) -> Result<()> {
        let base = format!("{}/documents", self.item_path(key).await?);
        for n in 1..=versions {
            let path = if n == 1 {
                base.clone()
            } else {
                format!("{base}/1/versions")
            };
            let published = self
                .app
                .send(
                    Method::POST,
                    &path,
                    Some(&self.session),
                    Some(json!({ "title": "The plan", "source": format!("# Plan\n\nVersion {n}.\n") })),
                )
                .await?;
            anyhow::ensure!(
                published.status == StatusCode::CREATED,
                "publish failed: {}",
                published.body
            );
        }
        Ok(())
    }

    async fn doc_review(&self, run: &str, key: &str, document: u32) -> Result<TestResponse> {
        self.ask_in_run(
            run,
            key,
            json!({ "kind": "document_review", "text": "The plan", "document": document }),
        )
        .await
    }
}

fn question(item: &Value, number: u64) -> &Value {
    item["questions"]
        .as_array()
        .and_then(|all| all.iter().find(|q| q["number"] == json!(number)))
        .unwrap_or(&Value::Null)
}

#[gtest]
#[tokio::test]
async fn a_document_review_is_of_the_latest_version_with_the_documents_name_as_its_piece() -> Result<()> {
    // Arrange
    let w = world().await?;
    let (key, run) = w.task_in_a_done_run(1).await?;
    w.publish(&key, 2).await?;

    // Act
    let asked = w.doc_review(&run, &key, 1).await?;

    // Assert
    expect_that!(asked.status, eq(StatusCode::CREATED));
    let review = question(&asked.body, 1);
    expect_that!(review["kind"], eq(&json!("document_review")));
    expect_that!(review["choices"], eq(&json!(["Approve", "Request changes"])));
    expect_that!(
        review["review"],
        eq(
            &json!({ "link": format!("https://upheap.example/h/ada/personal/{key}/d1"), "piece": format!("{key}.d1"), "round": 1 })
        )
    );
    expect_that!(review["document"], eq(&json!({ "number": 1, "version": 2 })));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_document_review_is_refused_by_hand_for_an_unknown_document_and_with_a_piece_or_link() -> Result<()> {
    // Arrange
    let w = world().await?;
    let (key, run) = w.task_in_a_done_run(1).await?;
    w.publish(&key, 1).await?;
    let by_hand = w
        .app
        .send(
            Method::POST,
            &format!("{}/questions", w.item_path(&key).await?),
            Some(&w.session),
            Some(json!({ "kind": "document_review", "text": "x", "document": 1 })),
        )
        .await?;

    // Act
    let unknown = w.doc_review(&run, &key, 7).await?;
    let no_document = w
        .ask_in_run(&run, &key, json!({ "kind": "document_review", "text": "x" }))
        .await?;
    let with_piece = w
        .ask_in_run(
            &run,
            &key,
            json!({ "kind": "document_review", "text": "x", "document": 1, "piece": "p" }),
        )
        .await?;
    let with_link = w
        .ask_in_run(
            &run,
            &key,
            json!({ "kind": "document_review", "text": "x", "document": 1, "link": "https://example.com/d1" }),
        )
        .await?;
    let with_choices = w
        .ask_in_run(
            &run,
            &key,
            json!({ "kind": "document_review", "text": "x", "document": 1, "choices": ["a", "b"] }),
        )
        .await?;

    // Assert
    expect_that!(by_hand.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&by_hand), some(eq("question_needs_do_turn")));
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    expect_that!(no_document.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(with_piece.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(with_link.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(with_choices.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_second_document_review_waits_for_the_first_and_is_the_next_round_once_answered() -> Result<()> {
    // Arrange
    let w = world().await?;
    let (key, run) = w.task_in_a_done_run(1).await?;
    w.publish(&key, 1).await?;
    w.doc_review(&run, &key, 1).await?;

    // Act
    let while_open = w.doc_review(&run, &key, 1).await?;
    let changes = w.reply(&key, 1, 1, Some("The scope is too wide")).await?;
    let again = w.doc_review(&run, &key, 1).await?;

    // Assert
    expect_that!(while_open.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&while_open), some(eq("review_open")));
    expect_that!(changes.status, eq(StatusCode::OK));
    expect_that!(question(&changes.body, 1)["reply"]["picked"], eq(&json!([1])));
    expect_that!(
        question(&changes.body, 1)["reply"]["comment"],
        eq(&json!("The scope is too wide"))
    );
    expect_that!(again.status, eq(StatusCode::CREATED));
    expect_that!(question(&again.body, 2)["review"]["round"], eq(&json!(2)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn any_question_may_point_at_a_document() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.defined_task("Paint the fence", 1).await?;
    w.publish(&key, 1).await?;
    let path = format!("{}/questions", w.item_path(&key).await?);

    // Act
    let asked = w
        .app
        .send(
            Method::POST,
            &path,
            Some(&w.session),
            Some(json!({ "kind": "question", "text": "Which colour?", "document": 1 })),
        )
        .await?;
    let unknown = w
        .app
        .send(
            Method::POST,
            &path,
            Some(&w.session),
            Some(json!({ "kind": "question", "text": "Which colour?", "document": 4 })),
        )
        .await?;

    // Assert
    expect_that!(asked.status, eq(StatusCode::CREATED));
    expect_that!(
        question(&asked.body, 1)["document"],
        eq(&json!({ "number": 1, "version": null }))
    );
    expect_that!(question(&asked.body, 1)["review"], eq(&Value::Null));
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}
