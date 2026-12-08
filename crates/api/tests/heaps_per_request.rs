//! One request ranks at most a fixed number of heaps (the tests lower it to 2): the list across heaps, Waiting for me
//! and a heap's list with its children keep those with the caller's highest heap priority and say how many they left
//! out.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::TestApp;
use googletest::prelude::*;
use serde_json::{Value, json};

const CAP: usize = 2;

/// Ada, and three heaps beside her personal one that sort in the order of their names.
struct World {
    app: TestApp,
    session: String,
    heaps: [String; 3],
}

async fn world(priorities: [i64; 3]) -> Result<World> {
    let app = TestApp::start_with_max_heaps_per_request(CAP).await?;
    let (session, personal) = app.register("ada@example.test").await?;
    let mut heaps = Vec::new();
    for (name, priority) in ["Aaa", "Bbb", "Ccc"].into_iter().zip(priorities) {
        let heap = app.child_heap(&session, &personal, name).await?;
        let set = app.set_priority(&session, &heap, priority).await?;
        anyhow::ensure!(set.status == StatusCode::OK, "priority failed: {}", set.body);
        heaps.push(heap);
    }
    let heaps = <[String; 3]>::try_from(heaps).map_err(|_| anyhow::anyhow!("three heaps"))?;
    Ok(World { app, session, heaps })
}

async fn get(app: &TestApp, session: &str, path: &str) -> Result<Value> {
    let response = app.send(Method::GET, path, Some(session), None).await?;
    anyhow::ensure!(response.status == StatusCode::OK, "get failed: {}", response.body);
    Ok(response.body)
}

fn titles(list: &Value, group: &str, title_of: impl Fn(&Value) -> &Value) -> Vec<String> {
    let mut titles: Vec<String> = list[group]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| title_of(row).as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    titles.sort();
    titles
}

#[gtest]
#[tokio::test]
async fn the_list_across_heaps_leaves_out_the_heap_with_the_lowest_priority() -> Result<()> {
    // Arrange
    let w = world([3, 1, 2]).await?;
    for (heap, title) in w.heaps.iter().zip(["In Aaa", "In Bbb", "In Ccc"]) {
        w.app.new_item(&w.session, heap, json!({ "title": title })).await?;
    }

    // Act
    let list = get(&w.app, &w.session, "/api/v1/me/items").await?;

    // Assert
    expect_that!(
        titles(&list, "ranked", |row| &row["entry"]["item"]["title"]),
        elements_are![eq("In Aaa"), eq("In Ccc")]
    );
    expect_that!(list["count"], eq(&json!(2)));
    expect_that!(list["heaps_left_out"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_list_across_heaps_leaves_nothing_out_under_the_cap() -> Result<()> {
    // Arrange
    let w = world([3, 1, 2]).await?;
    for heap in &w.heaps[..2] {
        w.app.new_item(&w.session, heap, json!({ "title": "An item" })).await?;
    }

    // Act
    let list = get(&w.app, &w.session, "/api/v1/me/items").await?;

    // Assert
    expect_that!(list["count"], eq(&json!(2)));
    expect_that!(list["heaps_left_out"], eq(&json!(0)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn equal_priorities_keep_the_earlier_heap() -> Result<()> {
    // Arrange
    let w = world([1, 1, 1]).await?;
    for (heap, title) in w.heaps.iter().zip(["In Aaa", "In Bbb", "In Ccc"]) {
        w.app.new_item(&w.session, heap, json!({ "title": title })).await?;
    }

    // Act
    let list = get(&w.app, &w.session, "/api/v1/me/items").await?;

    // Assert
    expect_that!(
        titles(&list, "ranked", |row| &row["entry"]["item"]["title"]),
        elements_are![eq("In Aaa"), eq("In Bbb")]
    );
    expect_that!(list["heaps_left_out"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn waiting_for_me_leaves_out_the_rows_of_the_heap_with_the_lowest_priority() -> Result<()> {
    // Arrange
    let w = world([3, 1, 2]).await?;
    for (heap, title) in w.heaps.iter().zip(["In Aaa", "In Bbb", "In Ccc"]) {
        let item = w.app.new_item(&w.session, heap, json!({ "title": title })).await?;
        let key = item["key"].as_str().context("key")?;
        let asked = w
            .app
            .send(
                Method::POST,
                &format!("{}/items/{key}/questions", w.app.heap_url(heap).await?),
                Some(&w.session),
                Some(json!({ "kind": "question", "text": "Which one?" })),
            )
            .await?;
        anyhow::ensure!(asked.status == StatusCode::CREATED, "ask failed: {}", asked.body);
    }

    // Act
    let waiting = get(&w.app, &w.session, "/api/v1/me/waiting").await?;

    // Assert
    expect_that!(
        titles(&waiting, "rows", |row| &row["item"]["title"]),
        elements_are![eq("In Aaa"), eq("In Ccc")]
    );
    expect_that!(waiting["count"], eq(&json!(2)));
    expect_that!(waiting["heaps_left_out"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_with_children_keeps_itself_and_the_child_with_the_higher_priority() -> Result<()> {
    // Arrange
    let w = world([1, 1, 1]).await?;
    let parent = &w.heaps[0];
    let team = w.app.heap_url(parent).await?;
    let team = team.split("/heaps/").next().context("heap url")?.to_owned();
    for (name, priority) in [("Low child", 1), ("High child", 3)] {
        let made = w
            .app
            .send(
                Method::POST,
                &format!("{team}/heaps"),
                Some(&w.session),
                Some(json!({ "name": name, "parent_id": parent })),
            )
            .await?;
        anyhow::ensure!(made.status == StatusCode::CREATED, "heap failed: {}", made.body);
        let child = made.body["id"].as_str().context("id")?;
        let set = w.app.set_priority(&w.session, child, priority).await?;
        anyhow::ensure!(set.status == StatusCode::OK, "priority failed: {}", set.body);
        w.app.new_item(&w.session, child, json!({ "title": name })).await?;
    }
    w.app
        .new_item(&w.session, parent, json!({ "title": "In parent" }))
        .await?;

    // Act
    let list = get(
        &w.app,
        &w.session,
        &format!("{}/items?children=direct", w.app.heap_url(parent).await?),
    )
    .await?;

    // Assert
    expect_that!(
        titles(&list, "ranked", |row| &row["item"]["title"]),
        elements_are![eq("High child"), eq("In parent")]
    );
    expect_that!(list["child_heaps"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(list["child_heaps"][0]["name"], eq(&json!("High child")));
    expect_that!(list["heaps_left_out"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_filter_on_a_team_parameters_option_leaves_out_the_children_without_it_before_the_cap() -> Result<()> {
    // Arrange: a team parameter used by the parent and two of its four children. The children without it have the
    // highest priority, one with no parameters and one with a parameter of its own.
    let w = world([1, 1, 1]).await?;
    let parent = &w.heaps[0];
    let team = w.app.heap_url(parent).await?;
    let team = team.split("/heaps/").next().context("heap url")?.to_owned();
    let tier = w
        .app
        .send(
            Method::POST,
            &format!("{team}/parameters"),
            Some(&w.session),
            Some(json!({ "name": "Tier", "options": ["Gold"] })),
        )
        .await?;
    anyhow::ensure!(tier.status == StatusCode::CREATED, "parameter failed: {}", tier.body);
    let tier_id = tier.body["id"].as_str().context("parameter id")?;
    let gold = tier.body["options"][0]["id"].as_str().context("option")?;
    let use_tier = async |heap: &str| -> Result<()> {
        let used = w
            .app
            .send(
                Method::POST,
                &format!("{}/parameters/{tier_id}/use", w.app.heap_url(heap).await?),
                Some(&w.session),
                None,
            )
            .await?;
        anyhow::ensure!(used.status == StatusCode::OK, "use failed: {}", used.body);
        Ok(())
    };
    use_tier(parent).await?;
    w.app
        .new_item(
            &w.session,
            parent,
            json!({ "title": "In parent", "parameter_values": { tier_id: gold } }),
        )
        .await?;
    for (name, priority, uses_tier, own_parameter) in [
        ("Tier low", 1, true, false),
        ("Tier mid", 2, true, false),
        ("No parameters", 3, false, false),
        ("Own parameter", 3, false, true),
    ] {
        let made = w
            .app
            .send(
                Method::POST,
                &format!("{team}/heaps"),
                Some(&w.session),
                Some(json!({ "name": name, "parent_id": parent })),
            )
            .await?;
        anyhow::ensure!(made.status == StatusCode::CREATED, "heap failed: {}", made.body);
        let child = made.body["id"].as_str().context("id")?;
        let set = w.app.set_priority(&w.session, child, priority).await?;
        anyhow::ensure!(set.status == StatusCode::OK, "priority failed: {}", set.body);
        let mut item = json!({ "title": name });
        if uses_tier {
            use_tier(child).await?;
            item["parameter_values"] = json!({ tier_id: gold });
        }
        if own_parameter {
            let own = w
                .app
                .send(
                    Method::POST,
                    &format!("{}/parameters", w.app.heap_url(child).await?),
                    Some(&w.session),
                    Some(json!({ "name": "Area", "options": ["Web"] })),
                )
                .await?;
            anyhow::ensure!(own.status == StatusCode::CREATED, "own parameter failed: {}", own.body);
        }
        w.app.new_item(&w.session, child, item).await?;
    }

    // Act
    let list = get(
        &w.app,
        &w.session,
        &format!("{}/items?children=direct&param={gold}", w.app.heap_url(parent).await?),
    )
    .await?;

    // Assert: of the two children that use the parameter, the cap keeps the one with the higher priority.
    expect_that!(
        titles(&list, "ranked", |row| &row["item"]["title"]),
        elements_are![eq("In parent"), eq("Tier mid")]
    );
    expect_that!(list["child_heaps"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(list["child_heaps"][0]["name"], eq(&json!("Tier mid")));
    expect_that!(list["heaps_left_out"], eq(&json!(1)));
    Ok(())
}
