//! Heaps under heaps: setting and clearing a heap's parent, the refusals, and archiving and unarchiving down the tree.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

/// Ada, admin of her personal team, with the ID of the team and of the heap it starts with.
struct Ada {
    app: TestApp,
    session: String,
    team: String,
    home: String,
}

async fn ada() -> Result<Ada> {
    let app = TestApp::start().await?;
    let (session, home) = app.register("ada@example.test").await?;
    let me = app.send(Method::GET, "/api/v1/me", Some(&session), None).await?;
    let team = me.body["teams"][0]["id"].as_str().context("no team")?.to_owned();
    Ok(Ada {
        app,
        session,
        team,
        home,
    })
}

impl Ada {
    /// Makes a heap called `name` in her team, under `parent` when there is one, and returns its ID.
    async fn heap(&self, name: &str, parent: Option<&str>) -> Result<String> {
        let created = self.create(name, parent).await?;
        anyhow::ensure!(created.status == StatusCode::CREATED, "create failed: {}", created.body);
        Ok(created.body["id"].as_str().context("no id")?.to_owned())
    }

    async fn create(&self, name: &str, parent: Option<&str>) -> Result<TestResponse> {
        let mut body = json!({ "name": name });
        if let Some(parent) = parent {
            body["parent_id"] = json!(parent);
        }
        self.app
            .send(
                Method::POST,
                &format!("{}/heaps", self.app.team_url(&self.team).await?),
                Some(&self.session),
                Some(body),
            )
            .await
    }

    async fn get(&self, heap: &str) -> Result<Value> {
        let path = self.app.heap_url(heap).await?;
        Ok(self.app.send(Method::GET, &path, Some(&self.session), None).await?.body)
    }

    /// `PATCH` on the heap with `body`, at its current version.
    async fn patch(&self, heap: &str, body: Value) -> Result<TestResponse> {
        let path = self.app.heap_url(heap).await?;
        let version = self.get(heap).await?["version"].clone();
        self.app.patch(&self.session, &path, &version, body).await
    }

    async fn set_parent(&self, heap: &str, parent: Option<&str>) -> Result<TestResponse> {
        self.patch(heap, json!({ "parent_id": parent })).await
    }

    async fn post(&self, heap: &str, action: &str) -> Result<TestResponse> {
        let path = format!("{}/{action}", self.app.heap_url(heap).await?);
        self.app.send(Method::POST, &path, Some(&self.session), None).await
    }

    async fn archive(&self, heap: &str, with_descendants: bool) -> Result<TestResponse> {
        let path = format!("{}/archive", self.app.heap_url(heap).await?);
        let path = if with_descendants {
            format!("{path}?with_descendants=true")
        } else {
            path
        };
        self.app.send(Method::POST, &path, Some(&self.session), None).await
    }

    async fn archived(&self, heap: &str) -> Result<bool> {
        Ok(!self.get(heap).await?["archived_at"].is_null())
    }
}

fn code(response: &TestResponse) -> Option<&str> {
    response.body["code"].as_str()
}

/// The `parent_id` of the heap as `GET /me` lists it.
async fn parent_in_me(ada: &Ada, heap: &str) -> Result<Value> {
    let me = ada
        .app
        .send(Method::GET, "/api/v1/me", Some(&ada.session), None)
        .await?;
    me.body["teams"][0]["heaps"]
        .as_array()
        .context("no heaps")?
        .iter()
        .find(|listed| listed["id"] == json!(heap))
        .map(|listed| listed["parent_id"].clone())
        .context("heap not listed")
}

#[gtest]
#[tokio::test]
async fn an_admin_sets_and_clears_a_heap_parent() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let parent = ada.heap("Parent", None).await?;
    let child = ada.heap("Child", None).await?;
    let before = ada.get(&child).await?;

    // Act
    let set = ada.set_parent(&child, Some(&parent)).await?;
    let read = ada.get(&child).await?;
    let listed = parent_in_me(&ada, &child).await?;
    let again = ada.set_parent(&child, Some(&parent)).await?;
    let cleared = ada.set_parent(&child, None).await?;
    let after_clearing = ada.get(&child).await?;
    let entries = ada.app.audit_entries(&child).await?;

    // Assert
    // A heap made with no parent sits under the team's root heap.
    expect_that!(before["parent_id"], eq(&json!(ada.home)));
    expect_that!(set.status, eq(StatusCode::OK));
    expect_that!(set.body["parent_id"], eq(&json!(parent)));
    expect_that!(
        set.body["version"],
        eq(&json!(before["version"].as_u64().unwrap_or(0) + 1))
    );
    expect_that!(read["parent_id"], eq(&json!(parent)));
    expect_that!(listed, eq(&json!(parent)));
    expect_that!(again.body["version"], eq(&set.body["version"]));
    // Every heap but the root keeps a parent: clearing it is refused and nothing changes.
    expect_that!(cleared.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&cleared), some(eq("heap_needs_parent")));
    expect_that!(after_clearing, eq(&read));
    let changes: Vec<&Value> = entries
        .iter()
        .filter(|(action, _)| action == "heap_parent_changed")
        .map(|(_, diff)| diff)
        .collect();
    expect_that!(
        changes,
        elements_are![eq(&&json!({ "parent": {
                "before": { "id": ada.home, "name": "Personal" },
                "after": { "id": parent, "name": "Parent" },
            } })),]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_patch_that_renames_and_moves_a_heap_moves_its_version_once() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let parent = ada.heap("Parent", None).await?;
    let child = ada.heap("Child", None).await?;
    let version = ada.get(&child).await?["version"].as_u64().unwrap_or(0);

    // Act
    let patched = ada
        .patch(&child, json!({ "name": "Renamed", "parent_id": parent }))
        .await?;
    let actions: Vec<String> = ada
        .app
        .audit_entries(&child)
        .await?
        .into_iter()
        .map(|(action, _)| action)
        .collect();

    // Assert
    expect_that!(patched.status, eq(StatusCode::OK));
    expect_that!(patched.body["version"], eq(&json!(version + 1)));
    expect_that!(
        actions,
        elements_are![eq("heap_created"), eq("heap_updated"), eq("heap_parent_changed")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_cycle_is_refused_and_nothing_changes() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let top = ada.heap("Top", None).await?;
    let child = ada.heap("Child", Some(&top)).await?;
    let grandchild = ada.heap("Grandchild", Some(&child)).await?;

    // Act
    let own = ada.set_parent(&top, Some(&top)).await?;
    let under_child = ada.set_parent(&top, Some(&child)).await?;
    let under_grandchild = ada.set_parent(&top, Some(&grandchild)).await?;
    // The root has every other heap below it, so it can't take a parent either.
    let root_under_top = ada.set_parent(&ada.home, Some(&top)).await?;

    // Assert
    for refused in [&own, &under_child, &under_grandchild, &root_under_top] {
        expect_that!(refused.status, eq(StatusCode::CONFLICT));
        expect_that!(code(refused), some(eq("parent_cycle")));
    }
    expect_that!(ada.get(&top).await?["parent_id"], eq(&json!(ada.home)));
    expect_that!(ada.get(&top).await?["version"], eq(&json!(1)));
    expect_that!(ada.get(&ada.home).await?["parent_id"], eq(&Value::Null));
    expect_that!(ada.get(&ada.home).await?["version"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_parent_in_another_team_or_that_does_not_exist_is_not_found() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let heap = ada.heap("Heap", None).await?;
    let (_, other_team_heap) = ada.app.shared_heap(&ada.session).await?;
    let missing = "00000000-0000-7000-8000-000000000001";

    // Act
    let other_team = ada.set_parent(&heap, Some(&other_team_heap)).await?;
    let nonexistent = ada.set_parent(&heap, Some(missing)).await?;
    let on_create = ada.create("New", Some(&other_team_heap)).await?;

    // Assert
    for refused in [&other_team, &nonexistent, &on_create] {
        expect_that!(refused.status, eq(StatusCode::NOT_FOUND));
        expect_that!(code(refused), some(eq("not_found")));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_archived_heap_is_not_a_parent() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let archived = ada.heap("Archived", None).await?;
    let heap = ada.heap("Heap", None).await?;
    ada.archive(&archived, false).await?;

    // Act
    let patched = ada.set_parent(&heap, Some(&archived)).await?;
    let created = ada.create("New", Some(&archived)).await?;

    // Assert
    for refused in [&patched, &created] {
        expect_that!(refused.status, eq(StatusCode::CONFLICT));
        expect_that!(code(refused), some(eq("parent_archived")));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_member_cannot_set_a_parent_and_an_archived_heap_cannot_change_its_own() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let member = ada.app.register("member@example.test").await?.0;
    let (team, heap) = ada.app.shared_heap(&ada.session).await?;
    let me = ada.app.send(Method::GET, "/api/v1/me", Some(&member), None).await?;
    let user = me.body["user"]["id"].as_str().context("no user")?;
    ada.app.add_member(&team, user, domain::team::Role::Member).await?;
    let path = ada.app.heap_url(&heap).await?;
    let version = ada.get(&heap).await?["version"].clone();
    let parent = ada
        .app
        .send(
            Method::POST,
            &format!("{}/heaps", ada.app.team_url(&team).await?),
            Some(&ada.session),
            Some(json!({ "name": "Parent" })),
        )
        .await?
        .body["id"]
        .as_str()
        .context("no id")?
        .to_owned();

    // Act
    let by_member = ada
        .app
        .patch(&member, &path, &version, json!({ "parent_id": parent }))
        .await?;
    ada.app.set_heap_archived(&heap, true).await?;
    let archived = ada
        .app
        .patch(&ada.session, &path, &version, json!({ "parent_id": parent }))
        .await?;

    // Assert
    expect_that!(by_member.status, eq(StatusCode::FORBIDDEN));
    expect_that!(archived.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&archived), some(eq("heap_archived")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_new_heap_can_be_made_under_a_parent() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let parent = ada.heap("Parent", None).await?;

    // Act
    let created = ada.create("Child", Some(&parent)).await?;
    let entries = ada
        .app
        .audit_entries(created.body["id"].as_str().context("no id")?)
        .await?;

    // Assert
    expect_that!(created.status, eq(StatusCode::CREATED));
    expect_that!(created.body["parent_id"], eq(&json!(parent)));
    expect_that!(ada.get(&parent).await?["parent_id"], eq(&json!(ada.home)));
    expect_that!(entries.len(), eq(1));
    expect_that!(entries[0].0, eq("heap_created"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_makes_a_heap_only_under_the_heap_of_its_note() -> Result<()> {
    // Arrange: a live run on a held note in the personal heap, and a second heap of the team.
    let ada = ada().await?;
    let note_heap = ada.home.clone();
    let other = ada.heap("Other", None).await?;
    let held = ada
        .app
        .new_item(&ada.session, &note_heap, json!({ "title": "Held" }))
        .await?;
    let key = held["key"].as_str().context("no key")?;
    let sent = ada
        .app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", ada.app.heap_url(&note_heap).await?),
            Some(&ada.session),
            Some(json!({ "reach": "one", "accept_heap": true })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    let accepted = ada.app.accept_heap(&ada.session, &note_heap).await?;
    anyhow::ensure!(accepted.status.is_success(), "accept failed: {}", accepted.body);
    let heap_ref = ada
        .app
        .heap_url(&note_heap)
        .await?
        .strip_prefix("/api/v1/teams/")
        .context("heap url")?
        .replace("/heaps/", "/");
    let claimed = ada
        .app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&ada.session),
            Some(json!({ "heaps": [heap_ref] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);
    let run = claimed.body["run"]["id"].as_str().context("no run")?.to_owned();
    let in_run = |parent: String| {
        let (app, session, run) = (&ada.app, &ada.session, run.clone());
        let team = ada.team.clone();
        let origin = held["id"].clone();
        async move {
            app.send_with(
                Method::POST,
                &format!("{}/heaps", app.team_url(&team).await?),
                Some(session),
                Some(json!({
                    "name": "Made in a run",
                    "context": "What it is",
                    "origin_id": origin,
                    "parent_id": parent,
                })),
                &[CSRF, ("upheap-run", &run)],
            )
            .await
        }
    };

    // Act
    let elsewhere = in_run(other).await?;
    let under_note_heap = in_run(note_heap.clone()).await?;

    // Assert
    expect_that!(elsewhere.status, eq(StatusCode::FORBIDDEN));
    expect_that!(code(&elsewhere), some(eq("run_forbidden")));
    expect_that!(under_note_heap.status, eq(StatusCode::CREATED));
    expect_that!(under_note_heap.body["parent_id"], eq(&json!(note_heap)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn archiving_a_heap_with_active_heaps_under_it_asks_first() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let top = ada.heap("Top", None).await?;
    let child = ada.heap("Child", Some(&top)).await?;
    let grandchild = ada.heap("Grandchild", Some(&child)).await?;

    // Act
    let refused = ada.archive(&top, false).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("heap_has_descendants")));
    let listed: Vec<&Value> = refused.body["descendants"]
        .as_array()
        .context("no descendants")?
        .iter()
        .map(|heap| &heap["id"])
        .collect();
    expect_that!(listed, elements_are![eq(&&json!(child)), eq(&&json!(grandchild))]);
    for heap in [&top, &child, &grandchild] {
        expect_that!(ada.archived(heap).await?, eq(false));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn archiving_with_descendants_archives_them_and_takes_back_their_turns() -> Result<()> {
    // Arrange: a note sent to an agent in the grandchild.
    let ada = ada().await?;
    let top = ada.heap("Top", None).await?;
    let child = ada.heap("Child", Some(&top)).await?;
    let grandchild = ada.heap("Grandchild", Some(&child)).await?;
    let item = ada
        .app
        .new_item(&ada.session, &grandchild, json!({ "title": "Rotate the certs" }))
        .await?;
    let key = item["key"].as_str().context("no key")?;
    let item_path = format!("{}/items/{key}", ada.app.heap_url(&grandchild).await?);
    let sent = ada
        .app
        .send(
            Method::POST,
            &format!("{item_path}/turn"),
            Some(&ada.session),
            Some(json!({ "reach": "one", "accept_heap": true })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);

    // Act
    let archived = ada.archive(&top, true).await?;
    let top_entries = ada.app.audit_entries(&top).await?;
    let child_entries = ada.app.audit_entries(&child).await?;
    let item_entries = ada.app.audit_entries(item["id"].as_str().context("no id")?).await?;

    // Assert
    expect_that!(archived.status, eq(StatusCode::OK));
    for heap in [&top, &child, &grandchild] {
        expect_that!(ada.archived(heap).await?, eq(true));
    }
    expect_that!(
        top_entries.last().map(|(_, diff)| diff.get("archived_with")),
        some(none())
    );
    let named = json!({ "id": top, "name": "Top" });
    expect_that!(
        child_entries
            .last()
            .map(|(action, diff)| (action.as_str(), &diff["archived_with"])),
        some(eq(("heap_archived", &named)))
    );
    expect_that!(
        item_entries
            .iter()
            .filter(|(action, _)| action == "turn_taken_back")
            .count(),
        eq(1)
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unarchiving_brings_back_what_went_with_it_and_not_what_was_archived_before() -> Result<()> {
    // Arrange: Top over Early (archived on its own first) and Late, which has Under.
    let ada = ada().await?;
    let top = ada.heap("Top", None).await?;
    let early = ada.heap("Early", Some(&top)).await?;
    let late = ada.heap("Late", Some(&top)).await?;
    let under = ada.heap("Under", Some(&late)).await?;
    ada.archive(&early, false).await?;
    ada.archive(&top, true).await?;

    // Act
    let unarchived = ada.post(&top, "unarchive").await?;
    let under_entries = ada.app.audit_entries(&under).await?;

    // Assert
    expect_that!(unarchived.status, eq(StatusCode::OK));
    expect_that!(ada.archived(&top).await?, eq(false));
    expect_that!(ada.archived(&late).await?, eq(false));
    expect_that!(ada.archived(&under).await?, eq(false));
    expect_that!(ada.archived(&early).await?, eq(true));
    let named = json!({ "id": top, "name": "Top" });
    expect_that!(
        under_entries
            .last()
            .map(|(action, diff)| (action.as_str(), &diff["archived_with"])),
        some(eq(("heap_unarchived", &named)))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_under_an_archived_parent_cannot_be_unarchived() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let top = ada.heap("Top", None).await?;
    let child = ada.heap("Child", Some(&top)).await?;
    ada.archive(&top, true).await?;

    // Act
    let refused = ada.post(&child, "unarchive").await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&refused), some(eq("unarchive_parent_first")));
    expect_that!(ada.archived(&child).await?, eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn archiving_with_the_flag_a_heap_that_has_nothing_under_it_is_a_plain_archive() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    let heap = ada.heap("Alone", None).await?;

    // Act
    let archived = ada.archive(&heap, true).await?;

    // Assert
    expect_that!(archived.status, eq(StatusCode::OK));
    expect_that!(ada.archived(&heap).await?, eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_root_heap_keeps_its_name_and_slug_and_is_not_archived_but_takes_a_context() -> Result<()> {
    // Arrange
    let ada = ada().await?;
    ada.heap("Child", None).await?;

    // Act
    let renamed = ada.patch(&ada.home, json!({ "name": "Home" })).await?;
    let reslugged = ada.patch(&ada.home, json!({ "slug": "home" })).await?;
    let archived = ada.archive(&ada.home, true).await?;
    let described = ada.patch(&ada.home, json!({ "context": "Where it starts" })).await?;
    let no_parent = ada.set_parent(&ada.home, None).await?;
    let read = ada.get(&ada.home).await?;

    // Assert
    for refused in [&renamed, &reslugged, &archived] {
        expect_that!(refused.status, eq(StatusCode::CONFLICT));
        expect_that!(code(refused), some(eq("root_heap_fixed")));
    }
    expect_that!(described.status, eq(StatusCode::OK));
    expect_that!(no_parent.status, eq(StatusCode::OK));
    expect_that!(read["name"], eq(&json!("Personal")));
    expect_that!(read["slug"], eq(&json!("personal")));
    expect_that!(read["archived_at"], eq(&Value::Null));
    expect_that!(read["context"], eq(&json!("Where it starts")));
    expect_that!(read["version"], eq(&json!(2)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_tree_is_at_most_16_levels_deep() -> Result<()> {
    // Arrange
    // The root is level 1; 15 more make 16.
    let ada = ada().await?;
    let mut parent = ada.home.clone();
    for level in 2..=16 {
        parent = ada.heap(&format!("Level {level}"), Some(&parent)).await?;
    }
    let aside = ada.heap("Aside", None).await?;
    let below = ada.heap("Below aside", Some(&aside)).await?;

    // Act
    let too_deep = ada.create("Level 17", Some(&parent)).await?;
    let moved = ada.set_parent(&aside, Some(&parent)).await?;
    let one_level = ada.set_parent(&below, Some(&ada.home)).await?;

    // Assert
    expect_that!(too_deep.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&too_deep), some(eq("heap_tree_too_deep")));
    expect_that!(moved.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&moved), some(eq("heap_tree_too_deep")));
    expect_that!(one_level.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_team_has_at_most_1000_heaps() -> Result<()> {
    // Arrange
    // The team starts with its root heap.
    let ada = ada().await?;
    for n in 1..999 {
        ada.heap(&format!("Heap {n}"), None).await?;
    }

    // Act
    let thousandth = ada.create("Heap 1000", None).await?;
    let one_more = ada.create("Heap 1001", None).await?;

    // Assert
    expect_that!(thousandth.status, eq(StatusCode::CREATED));
    expect_that!(one_more.status, eq(StatusCode::CONFLICT));
    expect_that!(code(&one_more), some(eq("too_many_heaps")));
    Ok(())
}
