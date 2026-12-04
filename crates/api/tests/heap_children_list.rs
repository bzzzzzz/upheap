//! A heap's list with its direct children's items merged (`children=direct`).

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::TestApp;
use googletest::prelude::*;
use serde_json::{Value, json};

/// Ada, with a heap tree in her personal team: `parent` with the children `a` and `b` (archived), and `g` under `a`.
struct World {
    app: TestApp,
    session: String,
    team: String,
    parent: String,
    a: String,
    g: String,
}

async fn world() -> Result<World> {
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let me = app.send(Method::GET, "/api/v1/me", Some(&session), None).await?;
    let team = me.body["teams"][0]["id"].as_str().context("no team")?.to_owned();
    let mut world = World {
        app,
        session,
        team,
        parent: String::new(),
        a: String::new(),
        g: String::new(),
    };
    // Named so that the parent comes first in heap order, then its children.
    world.parent = world.heap("Aaa parent", None).await?;
    world.a = world.heap("Bbb child", Some(&world.parent)).await?;
    let b = world.heap("Ccc archived child", Some(&world.parent)).await?;
    world.g = world.heap("Ddd grandchild", Some(&world.a)).await?;
    world.item(&b, json!({ "title": "In archived" })).await?;
    let archived = world
        .app
        .send(
            Method::POST,
            &format!("{}/archive", world.app.heap_url(&b).await?),
            Some(&world.session),
            None,
        )
        .await?;
    anyhow::ensure!(archived.status == StatusCode::OK, "archive failed: {}", archived.body);
    Ok(world)
}

impl World {
    async fn heap(&self, name: &str, parent: Option<&str>) -> Result<String> {
        let mut body = json!({ "name": name });
        if let Some(parent) = parent {
            body["parent_id"] = json!(parent);
        }
        let created = self
            .app
            .send(
                Method::POST,
                &format!("{}/heaps", self.app.team_url(&self.team).await?),
                Some(&self.session),
                Some(body),
            )
            .await?;
        anyhow::ensure!(created.status == StatusCode::CREATED, "create failed: {}", created.body);
        Ok(created.body["id"].as_str().context("no id")?.to_owned())
    }

    /// Adds an item and returns its body.
    async fn item(&self, heap: &str, body: Value) -> Result<Value> {
        self.app.new_item(&self.session, heap, body).await
    }

    async fn list(&self, query: &str) -> Result<Value> {
        let list = self
            .app
            .send(
                Method::GET,
                &format!("{}/items?{query}", self.app.heap_url(&self.parent).await?),
                Some(&self.session),
                None,
            )
            .await?;
        anyhow::ensure!(list.status == StatusCode::OK, "list failed: {}", list.body);
        Ok(list.body)
    }

    /// Moves a new item to in progress.
    async fn start(&self, item: &Value) -> Result<()> {
        let id = item["id"].as_str().context("no id")?;
        let moved = self
            .app
            .patch(
                &self.session,
                &self.app.item_url(id).await?,
                &json!(1),
                json!({ "state": "in_progress" }),
            )
            .await?;
        anyhow::ensure!(moved.status == StatusCode::OK, "move failed: {}", moved.body);
        Ok(())
    }
}

fn titles(group: &Value) -> Vec<String> {
    group
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["item"]["title"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn positions(group: &Value) -> Vec<u64> {
    group
        .as_array()
        .map(|entries| entries.iter().filter_map(|entry| entry["position"].as_u64()).collect())
        .unwrap_or_default()
}

fn child_ids(list: &Value) -> Vec<String> {
    list["child_heaps"]
        .as_array()
        .map(|heaps| {
            heaps
                .iter()
                .filter_map(|h| h["id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn without_children_only_the_heaps_own_items_are_listed() -> Result<()> {
    // Arrange
    let w = world().await?;
    w.item(&w.parent, json!({ "title": "P1" })).await?;
    w.item(&w.a, json!({ "title": "A1" })).await?;

    // Act
    let off = w.list("").await?;
    let explicit = w.list("children=off").await?;

    // Assert
    expect_that!(titles(&off["ranked"]), elements_are![eq("P1")]);
    expect_that!(off["child_heaps"], eq(&json!([])));
    expect_that!(titles(&explicit["ranked"]), elements_are![eq("P1")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn direct_lists_the_heap_and_its_active_direct_children_only() -> Result<()> {
    // Arrange
    let w = world().await?;
    w.item(&w.parent, json!({ "title": "P1" })).await?;
    w.item(&w.parent, json!({ "title": "P2" })).await?;
    w.item(&w.a, json!({ "title": "A1" })).await?;
    w.item(&w.g, json!({ "title": "G1" })).await?;
    let started = w.item(&w.a, json!({ "title": "A2" })).await?;
    w.start(&started).await?;

    // Act
    let list = w.list("children=direct").await?;

    // Assert
    let mut ranked = titles(&list["ranked"]);
    ranked.sort();
    expect_that!(ranked, elements_are![eq("A1"), eq("P1"), eq("P2")]);
    expect_that!(titles(&list["pinned"]), elements_are![eq("A2")]);
    expect_that!(positions(&list["ranked"]), elements_are![eq(&1), eq(&2), eq(&3)]);
    expect_that!(positions(&list["pinned"]), elements_are![eq(&1)]);
    expect_that!(child_ids(&list), elements_are![eq(&w.a)]);
    expect_that!(list["heap"]["id"], eq(&json!(w.parent)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_callers_heap_priority_orders_the_merge() -> Result<()> {
    // Arrange
    let w = world().await?;
    w.item(&w.parent, json!({ "title": "P1" })).await?;
    w.item(&w.a, json!({ "title": "A1" })).await?;
    let equal = w.list("children=direct").await?;
    w.app.set_priority(&w.session, &w.a, 10).await?;

    // Act
    let raised = w.list("children=direct").await?;

    // Assert
    expect_that!(titles(&equal["ranked"]), elements_are![eq("P1"), eq("A1")]);
    expect_that!(titles(&raised["ranked"]), elements_are![eq("A1"), eq("P1")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_filter_on_an_option_of_the_heaps_own_parameter_leaves_the_children_out() -> Result<()> {
    // Arrange
    let w = world().await?;
    let parameter = w
        .app
        .send(
            Method::POST,
            &format!("{}/parameters", w.app.heap_url(&w.parent).await?),
            Some(&w.session),
            Some(json!({ "name": "Area", "options": ["Web"] })),
        )
        .await?;
    let option = parameter.body["options"][0]["id"].as_str().context("option")?;
    w.item(&w.parent, json!({ "title": "P1" })).await?;
    w.item(&w.a, json!({ "title": "A1" })).await?;

    // Act
    let list = w.list(&format!("children=direct&param={option}")).await?;
    let unfiltered = w.list("children=direct").await?;

    // Assert
    expect_that!(titles(&list["ranked"]), is_empty());
    expect_that!(list["child_heaps"], eq(&json!([])));
    expect_that!(child_ids(&unfiltered), elements_are![eq(&w.a)]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_filter_by_the_heaps_own_tag_matches_no_child_item_and_a_team_tag_matches_both() -> Result<()> {
    // Arrange
    let w = world().await?;
    let own = w.app.new_tag_id(&w.session, &w.parent, "own").await?;
    let team_tag = w
        .app
        .send(
            Method::POST,
            &format!("{}/tags", w.app.team_url(&w.team).await?),
            Some(&w.session),
            Some(json!({ "name": "shared" })),
        )
        .await?;
    let team_tag = team_tag.body["id"].as_str().context("team tag id")?.to_owned();
    w.item(&w.parent, json!({ "title": "P1", "tag_ids": [own, team_tag] }))
        .await?;
    w.item(&w.a, json!({ "title": "A1", "tag_ids": [team_tag] })).await?;

    // Act
    let by_own = w.list(&format!("children=direct&tag={own}")).await?;
    let by_team = w.list(&format!("children=direct&tag={team_tag}")).await?;

    // Assert
    expect_that!(titles(&by_own["ranked"]), elements_are![eq("P1")]);
    expect_that!(child_ids(&by_own), elements_are![eq(&w.a)]);
    expect_that!(titles(&by_team["ranked"]), unordered_elements_are![eq("P1"), eq("A1")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_counts_are_sums_over_the_heap_and_its_children() -> Result<()> {
    // Arrange
    let w = world().await?;
    w.item(&w.parent, json!({ "title": "P1" })).await?;
    let started = w.item(&w.a, json!({ "title": "A1" })).await?;
    w.start(&started).await?;
    w.item(&w.a, json!({ "title": "A2" })).await?;
    let blocked = w.item(&w.a, json!({ "title": "A3" })).await?;
    w.app
        .patch(
            &w.session,
            &w.app.item_url(blocked["id"].as_str().context("id")?).await?,
            &json!(1),
            json!({ "state": "blocked" }),
        )
        .await?;

    // Act
    let list = w.list("children=direct").await?;
    let own = w.list("").await?;

    // Assert
    expect_that!(list["in_progress_count"], eq(&json!(1)));
    expect_that!(list["hidden_count"], eq(&json!(1)));
    expect_that!(list["unfiltered_count"], eq(&json!(3)));
    expect_that!(own["unfiltered_count"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_childs_reminder_to_come_is_listed_with_the_heaps_own() -> Result<()> {
    // Arrange
    let w = world().await?;
    let reminder =
        |title: &str, date: &str| json!({ "title": title, "kind": "reminder", "due": { "date": date, "firm": false } });
    w.item(&w.parent, reminder("Later", "2099-03-01")).await?;
    w.item(&w.a, reminder("Sooner", "2099-02-01")).await?;

    // Act
    let shown = w.list("children=direct&reminders=shown").await?;
    let hidden = w.list("children=direct").await?;

    // Assert
    let reminders: Vec<&str> = shown["reminders"]
        .as_array()
        .context("reminders")?
        .iter()
        .filter_map(|item| item["title"].as_str())
        .collect();
    expect_that!(reminders, elements_are![eq(&"Sooner"), eq(&"Later")]);
    expect_that!(hidden["reminders"], eq(&json!([])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_saved_view_keeps_the_children_setting_and_reads_off_without_it() -> Result<()> {
    // Arrange
    let w = world().await?;
    let save = |name: &str, view: Value| {
        let name = name.to_owned();
        let w = &w;
        async move {
            let path = format!("{}/views", w.app.heap_url(&w.parent).await?);
            w.app
                .send(
                    Method::POST,
                    &path,
                    Some(&w.session),
                    Some(json!({ "name": name, "view": view })),
                )
                .await
        }
    };

    // Act
    let direct = save("With children", json!({ "children": "direct" })).await?;
    let plain = save("Plain", json!({})).await?;
    let listed = w
        .app
        .send(
            Method::GET,
            &format!("{}/views", w.app.heap_url(&w.parent).await?),
            Some(&w.session),
            None,
        )
        .await?;

    // Assert
    expect_that!(direct.status, eq(StatusCode::CREATED));
    expect_that!(plain.status, eq(StatusCode::CREATED));
    expect_that!(direct.body["view"]["children"], eq(&json!("direct")));
    expect_that!(plain.body["view"]["children"], eq(&json!("off")));
    expect_that!(listed.body["views"][1]["view"]["children"], eq(&json!("direct")));
    expect_that!(listed.body["views"][0]["view"]["children"], eq(&json!("off")));
    Ok(())
}
