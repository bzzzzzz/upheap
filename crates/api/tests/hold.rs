//! The hold on a held item: while one person's agent has an item, every write to it by anyone else is refused with
//! `item_held`, naming them, and what the reader may do is their own. The table of every route is in
//! `access_control.rs`.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

const PR: &str = "https://example.test/pull/1";

/// Ada and Ben in one shared team with one heap, which is among both their agent heaps. Ben is an admin, so an admin
/// gets nothing extra here, and he can remove Ada from the team.
struct World {
    app: TestApp,
    ada: String,
    ben: String,
    ada_id: String,
    team: String,
    heap: String,
    /// `team/heap` by slug, as the queue names it.
    heap_ref: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada").await?;
    let (ben, _) = app.register_as("ben@example.test", "Ben").await?;
    let (team, heap) = app.shared_heap(&ada).await?;
    let ada_id = user_id(&app, &ada).await?;
    let ben_id = user_id(&app, &ben).await?;
    app.add_member(&team, &ben_id, Role::Admin).await?;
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
        team,
        heap,
        heap_ref,
    })
}

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("no user id")?.to_owned())
}

fn code(response: &TestResponse) -> Option<&str> {
    response.body["code"].as_str()
}

fn title(response: &TestResponse) -> &str {
    response.body["title"].as_str().unwrap_or_default()
}

fn actions(value: &Value) -> Vec<&str> {
    value["allowed_actions"]
        .as_array()
        .map(|all| all.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

impl World {
    async fn item_path(&self, key: &str) -> Result<String> {
        Ok(format!("{}/items/{key}", self.app.heap_url(&self.heap).await?))
    }

    async fn get(&self, session: &str, key: &str) -> Result<Value> {
        let path = self.item_path(key).await?;
        Ok(self.app.send(Method::GET, &path, Some(session), None).await?.body)
    }

    /// A note, with a description so an agent can take it.
    async fn note(&self, session: &str, title: &str) -> Result<String> {
        let item = self
            .app
            .new_item(session, &self.heap, json!({ "title": title, "description": "Why" }))
            .await?;
        Ok(item["key"].as_str().context("no key")?.to_owned())
    }

    /// A defined task with one step, so a turn sent now goes to done.
    async fn defined_task(&self, session: &str, title: &str) -> Result<String> {
        let key = self.note(session, title).await?;
        let made = self.edit(session, &key, json!({ "kind": "task" })).await?;
        anyhow::ensure!(made.status == StatusCode::OK, "to task failed: {}", made.body);
        let step = self
            .app
            .send(
                Method::POST,
                &format!("{}/steps", self.item_path(&key).await?),
                Some(session),
                Some(json!({ "title": "Order the certs" })),
            )
            .await?;
        anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);
        let defined = self.edit(session, &key, json!({ "stage": "defined" })).await?;
        anyhow::ensure!(defined.status == StatusCode::OK, "stage failed: {}", defined.body);
        Ok(key)
    }

    /// Edits the item at the version `session` reads.
    async fn edit(&self, session: &str, key: &str, body: Value) -> Result<TestResponse> {
        let version = self.get(session, key).await?["version"].clone();
        self.app
            .patch(session, &self.item_path(key).await?, &version, body)
            .await
    }

    /// A task with a context and a step that `session` splits from `note`, which isn't sent yet. Returns its key.
    async fn split_task(&self, session: &str, note: &str, title: &str) -> Result<String> {
        let note_id = self.get(session, note).await?["id"].clone();
        let made = self
            .app
            .send(
                Method::POST,
                &format!("{}/items", self.app.heap_url(&self.heap).await?),
                Some(session),
                Some(json!({
                    "title": title,
                    "need": "expected",
                    "kind": "task",
                    "description": "Done when: it works.",
                    "origin": { "item_id": note_id, "age": "keep" },
                })),
            )
            .await?;
        anyhow::ensure!(made.status == StatusCode::CREATED, "split failed: {}", made.body);
        let key = made.body["key"].as_str().context("no key")?.to_owned();
        let step = self
            .app
            .send(
                Method::POST,
                &format!("{}/steps", self.item_path(&key).await?),
                Some(session),
                Some(json!({ "title": "Do it" })),
            )
            .await?;
        anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);
        Ok(key)
    }

    /// Ada's run says `became` on `note`.
    async fn ada_became_in_run(&self, run: &str, note: &str) -> Result<TestResponse> {
        self.app
            .send_with(
                Method::POST,
                &format!("{}/became", self.item_path(note).await?),
                Some(&self.ada),
                None,
                &[CSRF, ("upheap-run", run)],
            )
            .await
    }

    async fn comment(&self, session: &str, key: &str) -> Result<TestResponse> {
        self.app
            .send(
                Method::POST,
                &format!("{}/comments", self.item_path(key).await?),
                Some(session),
                Some(json!({ "body": "Use the internal CA." })),
            )
            .await
    }

    async fn send(&self, session: &str, key: &str, body: Value) -> Result<TestResponse> {
        self.app
            .send(
                Method::POST,
                &format!("{}/turn", self.item_path(key).await?),
                Some(session),
                Some(body),
            )
            .await
    }

    /// Ada sends the item to her agent and her loop claims it. Returns the run.
    async fn ada_sends_and_claims(&self, key: &str) -> Result<String> {
        let sent = self.send(&self.ada, key, json!({ "reach": "one" })).await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        self.claim_for_ada().await
    }

    async fn claim_for_ada(&self) -> Result<String> {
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
        Ok(claimed.body["run"]["id"].as_str().context("no run")?.to_owned())
    }

    async fn run_call(&self, run: &str, action: &str, body: Value) -> Result<TestResponse> {
        self.app
            .send(
                Method::POST,
                &format!("/api/v1/work/runs/{run}/{action}"),
                Some(&self.ada),
                Some(body),
            )
            .await
    }

    /// Asks a question or a review in `run`, on its item.
    async fn ask_in_run(&self, run: &str, key: &str, body: Value) -> Result<()> {
        let asked = self
            .app
            .send_with(
                Method::POST,
                &format!("{}/questions", self.item_path(key).await?),
                Some(&self.ada),
                Some(body),
                &[CSRF, ("upheap-run", run)],
            )
            .await?;
        anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
        Ok(())
    }

    async fn reply(&self, session: &str, key: &str) -> Result<TestResponse> {
        let item = self.get(session, key).await?;
        let version = item["questions"][0]["version"].clone();
        self.app
            .patch(
                session,
                &format!("{}/questions/1", self.item_path(key).await?),
                &version,
                json!({ "reply": { "comment": "Internal" } }),
            )
            .await
    }

    async fn take_back(&self, session: &str, key: &str) -> Result<TestResponse> {
        self.app
            .send(
                Method::DELETE,
                &format!("{}/turn", self.item_path(key).await?),
                Some(session),
                None,
            )
            .await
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
}

#[gtest]
#[tokio::test]
async fn a_teammates_edit_comment_and_reply_are_refused_and_change_nothing() -> Result<()> {
    // Arrange: Ada's agent holds the item and has asked a question on it.
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    let run = w.ada_sends_and_claims(&key).await?;
    w.ask_in_run(&run, &key, json!({ "kind": "question", "text": "Which CA?" }))
        .await?;
    let before = w.get(&w.ben, &key).await?;

    // Act
    let edit = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;
    let comment = w.comment(&w.ben, &key).await?;
    let reply = w.reply(&w.ben, &key).await?;
    let after = w.get(&w.ben, &key).await?;

    // Assert
    for refused in [&edit, &comment, &reply] {
        expect_that!(refused.status, eq(StatusCode::CONFLICT), "{}", refused.body);
        expect_that!(code(refused), some(eq("item_held")));
        expect_that!(title(refused), eq("Ada's agent has this item"));
        expect_that!(refused.body["item_key"], eq(&json!(key)));
    }
    expect_that!(after["version"], eq(&before["version"]));
    expect_that!(after["title"], eq(&before["title"]));
    expect_that!(after["comments"], eq(&json!([])));
    expect_that!(after["questions"][0]["state"], eq(&json!("open")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_holder_edits_and_comments_while_the_item_is_held() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    w.ada_sends_and_claims(&key).await?;

    // Act
    let edit = w.edit(&w.ada, &key, json!({ "title": "Rotate all the certs" })).await?;
    let comment = w.comment(&w.ada, &key).await?;

    // Assert
    expect_that!(edit.status, eq(StatusCode::OK), "{}", edit.body);
    expect_that!(comment.status, eq(StatusCode::CREATED), "{}", comment.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn placing_blocking_by_it_renaming_its_tags_and_the_heaps_context_stay_open_to_a_teammate() -> Result<()> {
    // Arrange: Ada's agent holds an item that carries a tag, and there is another item to place and block.
    let w = world().await?;
    let tag = w.app.new_tag_id(&w.ada, &w.heap, "Infra").await?;
    let held = w
        .app
        .new_item(
            &w.ada,
            &w.heap,
            json!({ "title": "Rotate the certs", "description": "Why", "tag_ids": [tag] }),
        )
        .await?;
    let key = held["key"].as_str().context("no key")?;
    let other = w.note(&w.ada, "Tidy the wiki").await?;
    w.ada_sends_and_claims(key).await?;
    let held = w.get(&w.ben, key).await?;
    let other_item = w.get(&w.ben, &other).await?;
    let heap_url = w.app.heap_url(&w.heap).await?;

    // Act
    let placed = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/place", w.item_path(key).await?),
            Some(&w.ben),
            Some(json!({ "anchor": other_item["id"], "side": "below" })),
            &[CSRF, ("if-match", &held["version"].to_string())],
        )
        .await?;
    let reset = w
        .app
        .send_with(
            Method::DELETE,
            &format!("{}/place", w.item_path(key).await?),
            Some(&w.ben),
            None,
            &[CSRF, ("if-match", &w.get(&w.ben, key).await?["version"].to_string())],
        )
        .await?;
    let blocked = w
        .edit(
            &w.ben,
            &other,
            json!({ "state": "blocked", "blocked_by_item_id": held["id"] }),
        )
        .await?;
    let tags = w
        .app
        .send(Method::GET, &format!("{heap_url}/tags"), Some(&w.ben), None)
        .await?;
    let tag_version = tags.body["tags"][0]["version"].clone();
    let renamed = w
        .app
        .patch(
            &w.ben,
            &format!("{heap_url}/tags/{tag}"),
            &tag_version,
            json!({ "name": "Platform" }),
        )
        .await?;
    let heap = w.app.send(Method::GET, &heap_url, Some(&w.ben), None).await?;
    let context = w
        .app
        .patch(
            &w.ben,
            &heap_url,
            &heap.body["version"],
            json!({ "context": "Where the work is reviewed" }),
        )
        .await?;

    // Assert
    for (what, response) in [
        ("place", &placed),
        ("reset", &reset),
        ("block", &blocked),
        ("rename tag", &renamed),
        ("context", &context),
    ] {
        expect_that!(response.status, eq(StatusCode::OK), "{what}: {}", response.body);
    }
    Ok(())
}

/// Ben splits a task from Ada's note and blocks it on another note, then Ada sends the note, so the task is held
/// with it. Returns the blocker's key, the task's key and the task as it is.
async fn held_task_blocked_on_a_note(w: &World) -> Result<(String, String, Value)> {
    let blocker = w.note(&w.ada, "Get the CA").await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let task = w.split_task(&w.ben, &note, "Rotate the certs").await?;
    let blocker_id = w.get(&w.ben, &blocker).await?["id"].clone();
    let blocked = w
        .edit(
            &w.ben,
            &task,
            json!({ "state": "blocked", "blocked_by_item_id": blocker_id }),
        )
        .await?;
    anyhow::ensure!(blocked.status == StatusCode::OK, "block failed: {}", blocked.body);
    let sent = w.send(&w.ada, &note, json!({ "reach": "one" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    Ok((blocker, task, blocked.body))
}

#[gtest]
#[tokio::test]
async fn a_teammate_closing_a_blocker_as_done_leaves_the_held_item_it_blocks_as_it_was() -> Result<()> {
    // Arrange
    let w = world().await?;
    let (blocker, held, blocked) = held_task_blocked_on_a_note(&w).await?;
    let entries_before = w.app.audit_entries(blocked["id"].as_str().context("no id")?).await?;

    // Act
    let closed = w.edit(&w.ben, &blocker, json!({ "state": "done" })).await?;
    let after = w.get(&w.ada, &held).await?;
    let entries_after = w.app.audit_entries(blocked["id"].as_str().context("no id")?).await?;

    // Assert
    expect_that!(closed.status, eq(StatusCode::OK), "{}", closed.body);
    expect_that!(after["state"], eq(&json!("blocked")));
    expect_that!(after["blocked_by"]["id"], eq(&blocked["blocked_by"]["id"]));
    expect_that!(after["blocker_gone"], not(eq(&Value::Null)));
    expect_that!(after["version"], eq(&blocked["version"]));
    expect_that!(entries_after.len(), eq(entries_before.len()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teammate_closing_a_blocker_as_done_leaves_an_item_held_by_its_own_turn_blocked() -> Result<()> {
    // Arrange: Ben blocks Ada's task on a note, then Ada sends the task, so its own turn holds it.
    let w = world().await?;
    let blocker = w.note(&w.ben, "Get the CA").await?;
    let task = w.defined_task(&w.ada, "Rotate the certs").await?;
    let blocker_id = w.get(&w.ben, &blocker).await?["id"].clone();
    let blocked = w
        .edit(
            &w.ben,
            &task,
            json!({ "state": "blocked", "blocked_by_item_id": blocker_id }),
        )
        .await?;
    anyhow::ensure!(blocked.status == StatusCode::OK, "block failed: {}", blocked.body);
    let sent = w.send(&w.ada, &task, json!({ "reach": "one" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let before = w.get(&w.ada, &task).await?;

    // Act
    let closed = w.edit(&w.ben, &blocker, json!({ "state": "done" })).await?;
    let after = w.get(&w.ada, &task).await?;

    // Assert
    expect_that!(closed.status, eq(StatusCode::OK), "{}", closed.body);
    expect_that!(after["state"], eq(&json!("blocked")));
    expect_that!(after["version"], eq(&before["version"]));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_holder_closing_a_blocker_as_done_frees_the_held_item_it_blocks() -> Result<()> {
    // Arrange
    let w = world().await?;
    let (blocker, held, blocked) = held_task_blocked_on_a_note(&w).await?;

    // Act
    let closed = w.edit(&w.ada, &blocker, json!({ "state": "done" })).await?;
    let after = w.get(&w.ada, &held).await?;

    // Assert
    expect_that!(closed.status, eq(StatusCode::OK), "{}", closed.body);
    expect_that!(after["state"], eq(&json!("open")));
    expect_that!(after["blocked_by"], eq(&Value::Null));
    expect_that!(
        after["version"],
        eq(&json!(blocked["version"].as_u64().unwrap_or(0) + 1))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_split_from_a_note_in_another_heap_waits_for_that_heaps_lock() -> Result<()> {
    // Arrange: a heap made from Ada's note, and a write in the note's heap (such as a send of the note) holding its
    // lock. SQLite locks the whole database, so this runs on MySQL and Postgres.
    let w = world().await?;
    if w.app.backend() == store::DbBackend::Sqlite {
        return Ok(());
    }
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let note_id = w.get(&w.ada, &note).await?["id"].clone();
    let made = w
        .app
        .send(
            Method::POST,
            &format!("{}/heaps", w.app.team_url(&w.team).await?),
            Some(&w.ada),
            Some(json!({ "name": "Cert rotation", "origin_id": note_id })),
        )
        .await?;
    anyhow::ensure!(made.status == StatusCode::CREATED, "heap failed: {}", made.body);
    let made_url = w
        .app
        .heap_url(made.body["id"].as_str().context("made heap id")?)
        .await?;
    let lock = w.app.hold_heap_lock(&w.heap).await?;

    // Act: Ben splits a task from the note into the made heap while the lock is held, then the lock is let go.
    let items_url = format!("{made_url}/items");
    let add = w.app.send(
        Method::POST,
        &items_url,
        Some(&w.ben),
        Some(json!({
            "title": "Rotate the certs",
            "need": "expected",
            "origin": { "item_id": note_id, "age": "keep" },
        })),
    );
    tokio::pin!(add);
    let while_locked = tokio::time::timeout(std::time::Duration::from_millis(500), &mut add).await;
    let waited = while_locked.is_err();
    drop(lock);
    let added = match while_locked {
        Ok(done) => done?,
        Err(_) => add.await?,
    };

    // Assert
    expect_that!(waited, eq(true), "the add didn't wait for the note's heap");
    expect_that!(added.status, eq(StatusCode::CREATED), "{}", added.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_held_item_offers_a_teammate_only_taking_it_back_and_its_holder_the_usual() -> Result<()> {
    // Arrange: Ada's agent holds a task with a step and a question.
    let w = world().await?;
    let key = w.defined_task(&w.ada, "Rotate the certs").await?;
    let run = w.ada_sends_and_claims(&key).await?;
    w.ask_in_run(&run, &key, json!({ "kind": "question", "text": "Which CA?" }))
        .await?;

    // Act
    let by_ben = w.get(&w.ben, &key).await?;
    let listed_for_ben = w.listed(&w.ben, &key).await?;
    let by_ada = w.get(&w.ada, &key).await?;

    // Assert
    for read in [&by_ben, &listed_for_ben] {
        expect_that!(actions(read), elements_are![eq(&"take_back")]);
        expect_that!(read["stage_choices"], eq(&json!([])));
    }
    expect_that!(by_ben["steps"][0]["allowed_actions"], eq(&json!([])));
    expect_that!(by_ben["questions"][0]["allowed_actions"], eq(&json!([])));
    expect_that!(actions(&by_ada), contains(eq(&"edit")));
    expect_that!(actions(&by_ada), contains(eq(&"take_back")));
    expect_that!(by_ada["steps"][0]["allowed_actions"], eq(&json!(["edit"])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_stays_held_while_its_run_finishes_after_the_heap_was_taken_out() -> Result<()> {
    // Arrange: Ada's agent has a run on the item, then she takes the heap out of her agent heaps.
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    w.ada_sends_and_claims(&key).await?;
    let url = format!("{}/agent?take_back=true", w.app.heap_url(&w.heap).await?);
    let left = w.app.send(Method::DELETE, &url, Some(&w.ada), None).await?;
    anyhow::ensure!(
        left.body["finishing"][0]["key"] == json!(key),
        "not finishing: {}",
        left.body
    );

    // Act
    let edit = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;

    // Assert
    expect_that!(edit.status, eq(StatusCode::CONFLICT), "{}", edit.body);
    expect_that!(code(&edit), some(eq("item_held")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teammate_writes_once_the_holder_is_removed_from_the_team() -> Result<()> {
    // Arrange
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    w.ada_sends_and_claims(&key).await?;
    let refused = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;

    // Act
    let removed = w
        .app
        .send(
            Method::DELETE,
            &w.app.member_url(&w.team, &w.ada_id).await?,
            Some(&w.ben),
            None,
        )
        .await?;
    let edit = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;

    // Assert
    expect_that!(code(&refused), some(eq("item_held")));
    expect_that!(removed.status, eq(StatusCode::NO_CONTENT));
    expect_that!(edit.status, eq(StatusCode::OK), "{}", edit.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_next_turn_of_a_send_all_the_way_is_held_at_once() -> Result<()> {
    // Arrange: Ada sends a note all the way, and her run makes it a defined task.
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    let sent = w.send(&w.ada, &key, json!({ "reach": "all_the_way" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let run = w.claim_for_ada().await?;
    let path = w.item_path(&key).await?;
    let version = w.get(&w.ada, &key).await?["version"].to_string();
    let task = w
        .app
        .send_with(
            Method::PATCH,
            &path,
            Some(&w.ada),
            Some(json!({ "kind": "task" })),
            &[CSRF, ("upheap-run", &run), ("if-match", &version)],
        )
        .await?;
    anyhow::ensure!(task.status == StatusCode::OK, "to task failed: {}", task.body);
    let step = w
        .app
        .send_with(
            Method::POST,
            &format!("{path}/steps"),
            Some(&w.ada),
            Some(json!({ "title": "Order the certs" })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;
    anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);

    // Act
    let reached = w
        .run_call(&run, "reached", json!({ "result": "Defined it", "stage": "defined" }))
        .await?;
    let edit = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;
    let item = w.get(&w.ben, &key).await?;

    // Assert
    expect_that!(reached.status, eq(StatusCode::OK), "{}", reached.body);
    expect_that!(item["holder"]["id"], eq(&json!(w.ada_id)));
    expect_that!(edit.status, eq(StatusCode::CONFLICT), "{}", edit.body);
    expect_that!(code(&edit), some(eq("item_held")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn taking_back_an_item_in_review_lets_the_teammate_write_and_send_it() -> Result<()> {
    // Arrange: Ada's agent asks for a review of a task.
    let w = world().await?;
    let key = w.defined_task(&w.ada, "Rotate the certs").await?;
    let run = w.ada_sends_and_claims(&key).await?;
    w.ask_in_run(
        &run,
        &key,
        json!({ "kind": "review", "text": "The change", "link": PR }),
    )
    .await?;

    // Act
    let taken = w.take_back(&w.ben, &key).await?;
    let after_take_back = w.get(&w.ben, &key).await?;
    let edit = w.edit(&w.ben, &key, json!({ "title": "Rotate all the certs" })).await?;
    let sent = w
        .send(&w.ben, &key, json!({ "reach": "one", "accept_heap": true }))
        .await?;
    let item = w.get(&w.ben, &key).await?;

    // Assert
    expect_that!(taken.status, eq(StatusCode::OK), "{}", taken.body);
    expect_that!(after_take_back["holder"], eq(&Value::Null));
    expect_that!(after_take_back["questions"][0]["state"], eq(&json!("withdrawn")));
    expect_that!(edit.status, eq(StatusCode::OK), "{}", edit.body);
    expect_that!(sent.status, eq(StatusCode::CREATED), "{}", sent.body);
    expect_that!(item["holder"]["display_name"], eq(&json!("Ben")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_whose_item_was_taken_back_and_sent_again_hears_the_run_refusal_not_the_hold() -> Result<()> {
    // Arrange: Ada's run is on the item, then Ben takes it back and sends it himself.
    let w = world().await?;
    let key = w.note(&w.ada, "Rotate the certs").await?;
    let run = w.ada_sends_and_claims(&key).await?;
    let taken = w.take_back(&w.ben, &key).await?;
    anyhow::ensure!(taken.status == StatusCode::OK, "take back failed: {}", taken.body);
    let sent = w
        .send(&w.ben, &key, json!({ "reach": "one", "accept_heap": true }))
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);

    // Act
    let comment = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/comments", w.item_path(&key).await?),
            Some(&w.ada),
            Some(json!({ "body": "Use the internal CA." })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;

    // Assert
    expect_that!(comment.status, eq(StatusCode::CONFLICT), "{}", comment.body);
    expect_that!(code(&comment), some(eq("run_over")), "{}", comment.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_task_split_from_a_held_note_is_held_with_it_until_the_note_s_turn_ends() -> Result<()> {
    // Arrange: Ben splits a task from Ada's note, then Ada sends the note.
    let w = world().await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let task = w.split_task(&w.ben, &note, "Rotate the certs").await?;
    let sent = w.send(&w.ada, &note, json!({ "reach": "one" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);

    // Act
    let refused = w
        .edit(&w.ben, &task, json!({ "title": "Rotate all the certs" }))
        .await?;
    let by_holder = w
        .edit(&w.ada, &task, json!({ "title": "Rotate the old certs" }))
        .await?;
    let taken_back = w.take_back(&w.ben, &note).await?;
    let after = w
        .edit(&w.ben, &task, json!({ "title": "Rotate all the certs" }))
        .await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT), "{}", refused.body);
    expect_that!(code(&refused), some(eq("item_held")));
    expect_that!(title(&refused), contains_substring("Ada"));
    expect_that!(refused.body["item_key"], eq(&json!(task)));
    expect_that!(by_holder.status, eq(StatusCode::OK), "{}", by_holder.body);
    expect_that!(taken_back.status, eq(StatusCode::OK), "{}", taken_back.body);
    expect_that!(after.status, eq(StatusCode::OK), "{}", after.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teammate_sees_a_task_split_from_a_held_note_as_held_with_it_until_the_note_s_turn_ends() -> Result<()> {
    // Arrange: Ben splits a task from Ada's note, Ada asks a question on it, then sends the note.
    let w = world().await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let task = w.split_task(&w.ben, &note, "Rotate the certs").await?;
    let asked = w
        .app
        .send(
            Method::POST,
            &format!("{}/questions", w.item_path(&task).await?),
            Some(&w.ada),
            Some(json!({ "kind": "question", "text": "Which CA?" })),
        )
        .await?;
    anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
    let sent = w.send(&w.ada, &note, json!({ "reach": "one" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);

    // Act
    let by_ben = w.get(&w.ben, &task).await?;
    let listed_for_ben = w.listed(&w.ben, &task).await?;
    let by_ada = w.get(&w.ada, &task).await?;
    let listed_for_ada = w.listed(&w.ada, &task).await?;
    let taken_back = w.take_back(&w.ben, &note).await?;
    let after = w.get(&w.ben, &task).await?;

    // Assert
    for read in [&by_ben, &listed_for_ben] {
        expect_that!(actions(read), is_empty());
        expect_that!(read["stage_choices"], eq(&json!([])));
        expect_that!(read["held_with_note"]["holder"]["id"], eq(&json!(w.ada_id)));
        expect_that!(read["waits_for_you"], eq(&json!(false)));
        expect_that!(read["holder"], eq(&Value::Null));
    }
    expect_that!(by_ben["steps"][0]["allowed_actions"], eq(&json!([])));
    expect_that!(by_ben["questions"][0]["allowed_actions"], eq(&json!([])));
    for read in [&by_ada, &listed_for_ada] {
        expect_that!(read["held_with_note"], eq(&Value::Null));
        expect_that!(actions(read), contains(eq(&"edit")));
    }
    expect_that!(taken_back.status, eq(StatusCode::OK), "{}", taken_back.body);
    expect_that!(after["held_with_note"], eq(&Value::Null));
    expect_that!(actions(&after), contains(eq(&"edit")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn became_passes_a_sent_all_the_way_note_s_turn_only_to_tasks_the_holder_made() -> Result<()> {
    // Arrange: Ben splits a task from Ada's note before she sends it all the way. Her run splits another.
    let w = world().await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let bens = w.split_task(&w.ben, &note, "Rotate the certs").await?;
    let sent = w.send(&w.ada, &note, json!({ "reach": "all_the_way" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let run = w.claim_for_ada().await?;
    let note_id = w.get(&w.ada, &note).await?["id"].clone();
    let made = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/items", w.app.heap_url(&w.heap).await?),
            Some(&w.ada),
            Some(json!({
                "title": "Rotate the keys",
                "need": "expected",
                "kind": "task",
                "description": "Done when: it works.",
                "origin": { "item_id": note_id, "age": "keep" },
            })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;
    anyhow::ensure!(made.status == StatusCode::CREATED, "split failed: {}", made.body);
    let adas = made.body["key"].as_str().context("no key")?.to_owned();
    let step = w
        .app
        .send_with(
            Method::POST,
            &format!("{}/steps", w.item_path(&adas).await?),
            Some(&w.ada),
            Some(json!({ "title": "Do it" })),
            &[CSRF, ("upheap-run", &run)],
        )
        .await?;
    anyhow::ensure!(step.status == StatusCode::CREATED, "step failed: {}", step.body);

    // Act
    let became = w.ada_became_in_run(&run, &note).await?;

    // Assert: only the task the holder's run made gets a turn.
    expect_that!(became.status, eq(StatusCode::OK), "{}", became.body);
    expect_that!(w.get(&w.ada, &bens).await?["turn"], eq(&Value::Null));
    expect_that!(w.get(&w.ada, &adas).await?["turn"]["reach"], eq(&json!("all_the_way")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn became_leaves_a_made_task_another_person_holds_as_it_is() -> Result<()> {
    // Arrange: Carl splits a task from Ada's note and sends it himself, then Ada sends the note all the way.
    let w = world().await?;
    let carl = w.app.register_as("carl@example.test", "Carl").await?.0;
    let carl_id = user_id(&w.app, &carl).await?;
    w.app.add_member(&w.team, &carl_id, Role::Admin).await?;
    w.app.accept_heap(&carl, &w.heap).await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let task = w.split_task(&carl, &note, "Rotate the certs").await?;
    let stage = w.get(&carl, &task).await?["stage"].clone();
    let carl_sent = w.send(&carl, &task, json!({ "reach": "one" })).await?;
    anyhow::ensure!(
        carl_sent.status == StatusCode::CREATED,
        "send failed: {}",
        carl_sent.body
    );
    let sent = w.send(&w.ada, &note, json!({ "reach": "all_the_way" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let run = w.claim_for_ada().await?;

    // Act
    let carls_edit = w.comment(&carl, &task).await?;
    let became = w.ada_became_in_run(&run, &note).await?;

    // Assert: Carl keeps working on the task he holds, and it keeps its stage and his open turn.
    let item = w.get(&w.ada, &task).await?;
    expect_that!(carls_edit.status, eq(StatusCode::CREATED), "{}", carls_edit.body);
    expect_that!(became.status, eq(StatusCode::OK), "{}", became.body);
    expect_that!(item["stage"], eq(&stage));
    expect_that!(item["turn"]["opened_by"]["id"], eq(&json!(carl_id)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_closed_task_split_from_a_held_note_cant_be_reopened_and_rewritten_by_a_teammate() -> Result<()> {
    // Arrange: Ben splits a task from Ada's note and closes it, then Ada sends the note.
    let w = world().await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let task = w.split_task(&w.ben, &note, "Rotate the certs").await?;
    let closed = w.edit(&w.ben, &task, json!({ "state": "wont_do" })).await?;
    anyhow::ensure!(closed.status == StatusCode::OK, "close failed: {}", closed.body);
    let sent = w.send(&w.ada, &note, json!({ "reach": "all_the_way" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);

    // Act
    let reopened = w
        .edit(
            &w.ben,
            &task,
            json!({ "state": "open", "title": "Rotate all the certs" }),
        )
        .await?;

    // Assert
    expect_that!(reopened.status, eq(StatusCode::CONFLICT), "{}", reopened.body);
    expect_that!(code(&reopened), some(eq("item_held")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn became_passes_no_turn_to_a_made_task_a_teammate_had_a_turn_on_while_the_note_was_sent() -> Result<()> {
    // Arrange: Ada splits two tasks from her note. Ben sends one to his agent and takes it back before she sends the
    // note all the way, and sends the other just before. Ben rewrites it under his turn, and his turn ends.
    let w = world().await?;
    let note = w.note(&w.ada, "Certs are a mess").await?;
    let before = w.split_task(&w.ada, &note, "Rotate the keys").await?;
    let during = w.split_task(&w.ada, &note, "Rotate the certs").await?;
    let bens_before = w.send(&w.ben, &before, json!({ "reach": "one" })).await?;
    anyhow::ensure!(
        bens_before.status == StatusCode::CREATED,
        "send failed: {}",
        bens_before.body
    );
    let ended_before = w.take_back(&w.ben, &before).await?;
    anyhow::ensure!(
        ended_before.status == StatusCode::OK,
        "take back failed: {}",
        ended_before.body
    );
    w.app.clock.advance(domain::Duration::from_minutes(1));
    let bens_during = w.send(&w.ben, &during, json!({ "reach": "one" })).await?;
    anyhow::ensure!(
        bens_during.status == StatusCode::CREATED,
        "send failed: {}",
        bens_during.body
    );
    let sent = w.send(&w.ada, &note, json!({ "reach": "all_the_way" })).await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let run = w.claim_for_ada().await?;
    let rewritten = w
        .edit(&w.ben, &during, json!({ "title": "Rotate all the certs" }))
        .await?;
    anyhow::ensure!(rewritten.status == StatusCode::OK, "edit failed: {}", rewritten.body);
    let ended_during = w.take_back(&w.ben, &during).await?;
    anyhow::ensure!(
        ended_during.status == StatusCode::OK,
        "take back failed: {}",
        ended_during.body
    );

    // Act
    let became = w.ada_became_in_run(&run, &note).await?;

    // Assert: the task Ben had a turn on while the note was sent stays unsent; the other gets Ada's turn.
    expect_that!(became.status, eq(StatusCode::OK), "{}", became.body);
    expect_that!(w.get(&w.ada, &during).await?["turn"], eq(&Value::Null));
    expect_that!(
        w.get(&w.ada, &before).await?["turn"]["reach"],
        eq(&json!("all_the_way"))
    );
    Ok(())
}
