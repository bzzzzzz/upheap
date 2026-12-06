//! The person's comments that come in while a run works: what `new-comments` returns, once, and the refusal of an end
//! write while one is unshown.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

/// A user with a sent item (`key`) in their personal heap, and a live run on it that has been shown its comments.
struct Scene {
    app: TestApp,
    session: String,
    /// The item's path.
    path: String,
    run: String,
}

/// `session` claims the next item of `heap` and returns the run's ID.
async fn claim(app: &TestApp, session: &str, heap: &str) -> Result<String> {
    let url = app.heap_url(heap).await?;
    let heap_ref = url
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(session),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    Ok(claimed.body["run"]["id"].as_str().context("no run")?.to_owned())
}

/// Adds an item to `heap` as `session`, sends it to an agent, and claims it. `earlier` comments come first.
async fn started(app: &TestApp, session: &str, heap: &str, earlier: &[&str]) -> Result<(String, String)> {
    app.accept_heap(session, heap).await?;
    let item = app
        .new_item(session, heap, json!({ "title": "Rotate the certs" }))
        .await?;
    let path = format!(
        "{}/items/{}",
        app.heap_url(heap).await?,
        item["key"].as_str().context("key")?
    );
    for body in earlier {
        let added = app
            .send(
                Method::POST,
                &format!("{path}/comments"),
                Some(session),
                Some(json!({ "body": body })),
            )
            .await?;
        anyhow::ensure!(added.status == StatusCode::CREATED, "comment failed: {}", added.body);
    }
    let sent = app
        .send(
            Method::POST,
            &format!("{path}/turn"),
            Some(session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let run = claim(app, session, heap).await?;
    Ok((path, run))
}

async fn scene(earlier: &[&str]) -> Result<Scene> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register_as("ada@example.test", "Ada").await?;
    let (path, run) = started(&app, &session, &heap, earlier).await?;
    Ok(Scene {
        app,
        session,
        path,
        run,
    })
}

impl Scene {
    /// The person comments.
    async fn comment(&self, body: &str) -> Result<()> {
        self.comment_as(&self.session, None, body).await
    }

    /// `session` comments, in `run` when it is one.
    async fn comment_as(&self, session: &str, run: Option<&str>, body: &str) -> Result<()> {
        let mut headers = vec![CSRF];
        if let Some(run) = run {
            headers.push(("upheap-run", run));
        }
        let path = format!("{}/comments", self.path);
        let added = self
            .app
            .send_with(
                Method::POST,
                &path,
                Some(session),
                Some(json!({ "body": body })),
                &headers,
            )
            .await?;
        anyhow::ensure!(added.status == StatusCode::CREATED, "comment failed: {}", added.body);
        Ok(())
    }

    async fn call(&self, action: &str, body: Option<Value>) -> Result<TestResponse> {
        self.call_in(&self.run, action, body).await
    }

    async fn call_in(&self, run: &str, action: &str, body: Option<Value>) -> Result<TestResponse> {
        self.app
            .send_with(
                Method::POST,
                &format!("/api/v1/work/runs/{run}/{action}"),
                Some(&self.session),
                body,
                &[CSRF, ("upheap-run", run)],
            )
            .await
    }

    async fn new_comments(&self) -> Result<TestResponse> {
        self.call("new-comments", None).await
    }

    /// POSTs `action` of the item in the run, the way an agent's `upheap item` command does.
    async fn item_write(&self, action: &str, body: Option<Value>) -> Result<TestResponse> {
        self.app
            .send_with(
                Method::POST,
                &format!("{}/{action}", self.path),
                Some(&self.session),
                body,
                &[CSRF, ("upheap-run", &self.run)],
            )
            .await
    }

    async fn ask(&self, kind: &str) -> Result<TestResponse> {
        self.app
            .send_with(
                Method::POST,
                &format!("{}/questions", self.path),
                Some(&self.session),
                Some(json!({ "kind": kind, "text": "Which CA?" })),
                &[CSRF, ("upheap-run", &self.run)],
            )
            .await
    }
}

fn bodies(response: &TestResponse) -> Vec<&str> {
    response.body["comments"]
        .as_array()
        .map(|comments| comments.iter().filter_map(|comment| comment["body"].as_str()).collect())
        .unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn comments_there_at_claim_are_not_returned_and_a_later_one_comes_once() -> Result<()> {
    // Arrange
    let s = scene(&["Before the run"]).await?;
    let before = s.new_comments().await?;

    // Act
    s.comment("Use the internal CA").await?;
    s.comment("And hurry").await?;
    let first = s.new_comments().await?;
    let second = s.new_comments().await?;

    // Assert
    expect_that!(before.status, eq(StatusCode::OK));
    expect_that!(bodies(&before), is_empty());
    expect_that!(first.status, eq(StatusCode::OK));
    expect_that!(bodies(&first), eq(&vec!["Use the internal CA", "And hurry"]));
    expect_that!(first.body["comments"][0]["number"], eq(&json!(2)));
    expect_that!(
        first.body["comments"][0]["created_by"]["display_name"],
        eq(&json!("Ada"))
    );
    expect_that!(first.body["key"].is_string(), eq(true));
    expect_that!(bodies(&second), is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_comment_the_run_wrote_itself_is_not_returned() -> Result<()> {
    // Arrange
    let s = scene(&[]).await?;
    s.comment_as(&s.session, Some(&s.run), "What I did").await?;

    // Act
    let shown = s.new_comments().await?;
    let reached = s.call("hand-back", Some(json!({ "reason": "Nothing to do" }))).await?;

    // Assert
    expect_that!(bodies(&shown), is_empty());
    expect_that!(reached.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_that_ended_gets_none_and_the_run_is_the_callers() -> Result<()> {
    // Arrange
    let s = scene(&[]).await?;
    let (bob, _) = s.app.register_as("bob@example.test", "Bob").await?;
    s.comment("Too late").await?;
    s.new_comments().await?;
    let ended = s.call("hand-back", Some(json!({ "reason": "Nothing to do" }))).await?;
    s.comment("After the end").await?;

    // Act
    let after = s.new_comments().await?;
    let other = s
        .app
        .send(
            Method::POST,
            &format!("/api/v1/work/runs/{}/new-comments", s.run),
            Some(&bob),
            None,
        )
        .await?;

    // Assert
    expect_that!(ended.status, eq(StatusCode::OK));
    expect_that!(after.status, eq(StatusCode::OK));
    expect_that!(bodies(&after), is_empty());
    expect_that!(other.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_end_write_is_refused_with_the_comment_until_it_has_been_shown() -> Result<()> {
    let writes: [(&str, Option<Value>); 3] = [
        ("reached", Some(json!({ "result": "Done" }))),
        ("hand-back", Some(json!({ "reason": "Nothing to do" }))),
        ("watch", Some(json!({ "url": "https://github.com/acme/app/pull/7" }))),
    ];
    for (action, body) in writes {
        // Arrange
        let s = scene(&[]).await?;
        s.comment("Stop, use the internal CA").await?;

        // Act
        let refused = s.call(action, body.clone()).await?;
        let again = s.call(action, body).await?;

        // Assert
        expect_that!(refused.status, eq(StatusCode::CONFLICT), "{action}");
        expect_that!(refused.body["code"], eq(&json!("unshown_comments")), "{action}");
        let title = refused.body["title"].as_str().unwrap_or_default();
        expect_that!(
            title,
            contains_substring("Act on it, then run the command again."),
            "{action}"
        );
        expect_that!(
            title,
            contains_substring("New comment from Ada while you work ("),
            "{action}"
        );
        expect_that!(
            title,
            contains_substring(".c1):\nStop, use the internal CA"),
            "{action}"
        );
        // The second try is not the refusal again; a reach that misses its goal says so instead.
        expect_that!(again.body["code"], not(eq(&json!("unshown_comments"))), "{action}");
        expect_that!(bodies(&s.new_comments().await?), is_empty(), "{action}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_question_in_the_run_is_refused_while_a_comment_is_unshown_and_goes_through_after() -> Result<()> {
    for kind in ["question", "request"] {
        // Arrange
        let s = scene(&[]).await?;
        s.comment("Check the CA first").await?;

        // Act
        let refused = s.ask(kind).await?;
        let again = s.ask(kind).await?;

        // Assert
        expect_that!(refused.status, eq(StatusCode::CONFLICT), "{kind}");
        expect_that!(refused.body["code"], eq(&json!("unshown_comments")), "{kind}");
        expect_that!(
            refused.body["title"].as_str().unwrap_or_default(),
            contains_substring("Check the CA first")
        );
        expect_that!(again.status, eq(StatusCode::CREATED), "{kind}: {}", again.body);
        let item = s.app.send(Method::GET, &s.path, Some(&s.session), None).await?;
        expect_that!(item.body["questions"].as_array().map(Vec::len), some(eq(1)), "{kind}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn finish_is_not_gated() -> Result<()> {
    // Arrange
    let s = scene(&[]).await?;
    s.comment("Unseen").await?;

    // Act
    let finished = s.call("finish", Some(json!({ "failure": "The tool crashed" }))).await?;

    // Assert
    expect_that!(finished.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teammates_run_is_shown_the_teammates_comment() -> Result<()> {
    // Arrange: Bob's agent works an item in a shared heap.
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada").await?;
    let (bob, _) = app.register_as("bob@example.test", "Bob").await?;
    let (team_id, heap) = app.shared_heap(&ada).await?;
    let me = app.send(Method::GET, "/api/v1/me", Some(&bob), None).await?;
    app.add_member(&team_id, me.body["user"]["id"].as_str().context("id")?, Role::Member)
        .await?;
    let (path, run) = started(&app, &bob, &heap, &[]).await?;
    let s = Scene {
        app,
        session: bob.clone(),
        path,
        run,
    };

    // Act
    s.comment_as(&bob, None, "From Bob").await?;
    let shown = s.new_comments().await?;

    // Assert
    expect_that!(bodies(&shown), eq(&vec!["From Bob"]));
    expect_that!(
        shown.body["comments"][0]["created_by"]["display_name"],
        eq(&json!("Bob"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_note_that_became_in_the_run_is_refused_while_a_comment_is_unshown_and_goes_through_after() -> Result<()> {
    // Arrange
    let s = scene(&[]).await?;
    let (items, _) = s.path.rsplit_once("/items/").context("item path")?;
    let note = s.app.send(Method::GET, &s.path, Some(&s.session), None).await?;
    let task = s
        .app
        .send_with(
            Method::POST,
            &format!("{items}/items"),
            Some(&s.session),
            Some(json!({
                "title": "Renew the certs",
                "need": "expected",
                "kind": "task",
                "description": "Done when: it works.",
                "origin": { "item_id": note.body["id"], "age": "keep" },
            })),
            &[CSRF, ("upheap-run", &s.run)],
        )
        .await?;
    anyhow::ensure!(task.status == StatusCode::CREATED, "task failed: {}", task.body);
    let step = s
        .app
        .send_with(
            Method::POST,
            &format!("{items}/items/{}/steps", task.body["key"].as_str().context("key")?),
            Some(&s.session),
            Some(json!({ "title": "Do it" })),
            &[CSRF, ("upheap-run", &s.run)],
        )
        .await?;
    anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);
    s.comment("Wait, keep it a note").await?;
    // Act
    let refused = s.item_write("became", None).await?;
    let again = s.item_write("became", None).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT), "{}", refused.body);
    expect_that!(refused.body["code"], eq(&json!("unshown_comments")));
    expect_that!(
        refused.body["title"].as_str().unwrap_or_default(),
        contains_substring("Wait, keep it a note")
    );
    expect_that!(again.status, eq(StatusCode::OK), "{}", again.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_note_made_a_step_in_the_run_is_refused_while_a_comment_is_unshown_and_goes_through_after() -> Result<()> {
    // Arrange: a task in the note's heap to take the step.
    let s = scene(&[]).await?;
    let (items, _) = s.path.rsplit_once("/items/").context("item path")?;
    let task = s
        .app
        .send(
            Method::POST,
            &format!("{items}/items"),
            Some(&s.session),
            Some(json!({ "title": "Renew the certs", "kind": "task", "need": "expected" })),
        )
        .await?;
    anyhow::ensure!(task.status == StatusCode::CREATED, "task failed: {}", task.body);
    s.comment("Not a step, a task of its own").await?;
    // Act
    let body = json!({ "task_id": task.body["id"] });
    let refused = s.item_write("to-step", Some(body.clone())).await?;
    let again = s.item_write("to-step", Some(body)).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT), "{}", refused.body);
    expect_that!(refused.body["code"], eq(&json!("unshown_comments")));
    expect_that!(
        refused.body["title"].as_str().unwrap_or_default(),
        contains_substring("Not a step, a task of its own")
    );
    expect_that!(again.status, eq(StatusCode::OK), "{}", again.body);
    Ok(())
}
