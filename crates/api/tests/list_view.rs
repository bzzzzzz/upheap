//! The list view parameters of `GET /heaps/{id}/items`: which states are pinned, shown or hidden, the filters and
//! the sort. Effort sets the priority order in these tests: with nothing else set, smaller effort ranks higher.

mod common;

use anyhow::Result;
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

/// Adds an item and returns its ID.
async fn add(app: &TestApp, session: &str, heap: &str, body: Value) -> Result<String> {
    let item = app.new_item(session, heap, body).await?;
    Ok(item["id"].as_str().unwrap_or_default().to_owned())
}

/// Moves a new item (version 1) to `state`.
async fn move_to(app: &TestApp, session: &str, item: &str, state: &str) -> Result<()> {
    let moved = app
        .patch(
            session,
            &app.item_url(&item).await?,
            &json!(1),
            json!({ "state": state }),
        )
        .await?;
    anyhow::ensure!(moved.status == StatusCode::OK, "move failed: {}", moved.body);
    Ok(())
}

async fn list(app: &TestApp, session: &str, heap: &str, query: &str) -> Result<TestResponse> {
    app.send(
        Method::GET,
        &format!("{}/items?{query}", app.heap_url(&heap).await?),
        Some(session),
        None,
    )
    .await
}

/// The titles of one group of the list.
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

/// A heap with an open, an in-progress and a blocked item.
async fn one_of_each_state(app: &TestApp, session: &str, heap: &str) -> Result<()> {
    add(app, session, heap, json!({ "title": "Open", "effort": "m" })).await?;
    let in_progress = add(app, session, heap, json!({ "title": "In progress" })).await?;
    move_to(app, session, &in_progress, "in_progress").await?;
    let blocked = add(app, session, heap, json!({ "title": "Blocked", "effort": "s" })).await?;
    move_to(app, session, &blocked, "blocked").await?;
    Ok(())
}

#[gtest]
#[tokio::test]
async fn by_default_in_progress_is_pinned_and_blocked_is_hidden_but_counted() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    one_of_each_state(&app, &session, &heap).await?;

    // Act
    let response = list(&app, &session, &heap, "").await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::OK));
    expect_that!(titles(&response.body["pinned"]), elements_are![eq("In progress")]);
    expect_that!(titles(&response.body["ranked"]), elements_are![eq("Open")]);
    expect_that!(titles(&response.body["blocked"]), is_empty());
    expect_that!(response.body["hidden_count"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn each_state_can_be_pinned_shown_or_hidden() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    one_of_each_state(&app, &session, &heap).await?;

    // Act
    let response = list(&app, &session, &heap, "open=hidden&in_progress=shown&blocked=pinned").await?;

    // Assert
    expect_that!(titles(&response.body["pinned"]), elements_are![eq("Blocked")]);
    expect_that!(titles(&response.body["ranked"]), elements_are![eq("In progress")]);
    expect_that!(response.body["hidden_count"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn shown_blocked_items_are_grouped_or_mixed_in_by_priority() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    one_of_each_state(&app, &session, &heap).await?;

    // Act
    let grouped = list(&app, &session, &heap, "blocked=shown").await?;
    let mixed = list(&app, &session, &heap, "blocked=shown&blocked_layout=mixed").await?;

    // Assert
    expect_that!(titles(&grouped.body["ranked"]), elements_are![eq("Open")]);
    expect_that!(titles(&grouped.body["blocked"]), elements_are![eq("Blocked")]);
    expect_that!(titles(&mixed.body["ranked"]), elements_are![eq("Blocked"), eq("Open")]);
    expect_that!(titles(&mixed.body["blocked"]), is_empty());
    expect_that!(mixed.body["hidden_count"], eq(&json!(0)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_tag_filter_keeps_matching_items_in_priority_order() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let infra = app.new_tag_id(&session, &heap, "infra").await?;
    let docs = app.new_tag_id(&session, &heap, "docs").await?;
    let other = app.new_tag_id(&session, &heap, "other").await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Large", "effort": "l", "tag_ids": [infra] }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Medium", "effort": "m", "tag_ids": [other] }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Small", "effort": "s", "tag_ids": [docs, infra] }),
    )
    .await?;

    // Act
    let response = list(&app, &session, &heap, &format!("tag={infra},{docs}")).await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::OK));
    expect_that!(
        titles(&response.body["ranked"]),
        elements_are![eq("Small"), eq("Large")]
    );
    expect_that!(response.body["ranked"][1]["position"], eq(&json!(2)));
    expect_that!(response.body["hidden_count"], eq(&json!(0)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_blocker_keeps_the_priority_of_a_blocked_item_that_is_filtered_out() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let infra = app.new_tag_id(&session, &heap, "infra").await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Medium", "effort": "m", "tag_ids": [infra] }),
    )
    .await?;
    let blocker = add(
        &app,
        &session,
        &heap,
        json!({ "title": "Large blocker", "effort": "l", "tag_ids": [infra] }),
    )
    .await?;
    let urgent = add(&app, &session, &heap, json!({ "title": "Urgent", "effort": "s" })).await?;
    let blocked = app
        .patch(
            &session,
            &app.item_url(&urgent).await?,
            &json!(1),
            json!({ "state": "blocked", "blocked_by_item_id": blocker }),
        )
        .await?;
    anyhow::ensure!(blocked.status == StatusCode::OK, "block failed: {}", blocked.body);

    // Act
    let response = list(&app, &session, &heap, &format!("tag={infra}")).await?;

    // Assert
    expect_that!(
        titles(&response.body["ranked"]),
        elements_are![eq("Large blocker"), eq("Medium")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_size_filters_keep_items_with_one_of_the_sizes() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Small", "effort": "s", "impact": "xl" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Medium", "effort": "m", "impact": "s" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Large", "effort": "l", "impact": "xl" }),
    )
    .await?;
    add(&app, &session, &heap, json!({ "title": "Unsized" })).await?;

    // Act
    let response = list(&app, &session, &heap, "effort=m,l&impact=xl").await?;

    // Assert
    expect_that!(titles(&response.body["ranked"]), elements_are![eq("Large")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_need_filter_keeps_items_with_one_of_the_needs() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Critical", "need": "critical" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Expected", "need": "expected" }),
    )
    .await?;
    add(&app, &session, &heap, json!({ "title": "Idea", "need": "idea" })).await?;

    // Act
    let response = list(&app, &session, &heap, "need=critical,expected").await?;

    // Assert
    expect_that!(
        titles(&response.body["ranked"]),
        unordered_elements_are![eq("Critical"), eq("Expected")]
    );
    expect_that!(response.body["unfiltered_count"], eq(&json!(3)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sorting_by_due_lists_the_soonest_first_and_renumbers_positions() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let due = |date: &str| json!({ "date": date, "firm": false });
    add(&app, &session, &heap, json!({ "title": "Small", "effort": "s" })).await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Medium", "effort": "m", "due": due("2027-06-01") }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Large", "effort": "l", "due": due("2027-03-01") }),
    )
    .await?;

    // Act
    let response = list(&app, &session, &heap, "sort=due").await?;

    // Assert
    expect_that!(
        titles(&response.body["ranked"]),
        elements_are![eq("Large"), eq("Medium"), eq("Small")]
    );
    expect_that!(response.body["ranked"][0]["position"], eq(&json!(1)));
    expect_that!(response.body["ranked"][2]["position"], eq(&json!(3)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_tag_of_another_heap_is_refused() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let (other_session, other_heap) = app.register("bob@example.test").await?;
    let foreign = app.new_tag_id(&other_session, &other_heap, "infra").await?;

    // Act
    let response = list(&app, &session, &heap, &format!("tag={foreign}")).await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(response.body["code"], eq(&json!("tag_not_in_heap")));
    expect_that!(response.body["field"], eq(&json!("tag")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unknown_sort_is_a_bad_request() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;

    // Act
    let response = list(&app, &session, &heap, "sort=title").await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(response.body["code"], eq(&json!("invalid_query")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn grouped_blocked_items_stay_in_priority_order_whatever_the_sort() -> Result<()> {
    // Arrange: small waits for large, so large inherits its priority and comes first; by effort it would be last.
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let small = add(&app, &session, &heap, json!({ "title": "Small", "effort": "s" })).await?;
    let large = add(&app, &session, &heap, json!({ "title": "Large", "effort": "l" })).await?;
    move_to(&app, &session, &large, "blocked").await?;
    let waits = app
        .patch(
            &session,
            &app.item_url(&small).await?,
            &json!(1),
            json!({ "state": "blocked", "blocked_by_item_id": large }),
        )
        .await?;
    anyhow::ensure!(waits.status == StatusCode::OK, "block failed: {}", waits.body);

    // Act
    let by_priority = list(&app, &session, &heap, "blocked=shown").await?;
    let by_effort = list(&app, &session, &heap, "blocked=shown&sort=effort").await?;

    // Assert
    expect_that!(
        titles(&by_effort.body["blocked"]),
        eq(&titles(&by_priority.body["blocked"]))
    );
    expect_that!(
        titles(&by_priority.body["blocked"]),
        elements_are![eq("Large"), eq("Small")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sorting_by_need_lists_the_most_needed_first() -> Result<()> {
    // Arrange: added from least to most needed, so the order comes from the sort.
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    add(&app, &session, &heap, json!({ "title": "Idea", "need": "idea" })).await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Nice", "need": "nice_to_have" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Critical", "need": "critical" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Expected", "need": "expected" }),
    )
    .await?;

    // Act
    let response = list(&app, &session, &heap, "sort=need").await?;

    // Assert
    expect_that!(
        titles(&response.body["ranked"]),
        elements_are![eq("Critical"), eq("Expected"), eq("Nice"), eq("Idea")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sorting_by_effort_and_by_impact_puts_unset_values_last() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    add(&app, &session, &heap, json!({ "title": "Unsized" })).await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Large", "effort": "l", "impact": "xl" }),
    )
    .await?;
    add(
        &app,
        &session,
        &heap,
        json!({ "title": "Small", "effort": "s", "impact": "s" }),
    )
    .await?;

    // Act
    let by_effort = list(&app, &session, &heap, "sort=effort").await?;
    let by_impact = list(&app, &session, &heap, "sort=impact").await?;

    // Assert
    expect_that!(
        titles(&by_effort.body["ranked"]),
        elements_are![eq("Small"), eq("Large"), eq("Unsized")]
    );
    expect_that!(
        titles(&by_impact.body["ranked"]),
        elements_are![eq("Large"), eq("Small"), eq("Unsized")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_hidden_count_only_counts_items_the_filters_keep() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let infra = app.new_tag_id(&session, &heap, "infra").await?;
    let tagged = add(&app, &session, &heap, json!({ "title": "Tagged", "tag_ids": [infra] })).await?;
    let untagged = add(&app, &session, &heap, json!({ "title": "Untagged" })).await?;
    for item in [&tagged, &untagged] {
        move_to(&app, &session, item, "blocked").await?;
    }

    // Act
    let filtered = list(&app, &session, &heap, &format!("tag={infra}")).await?;
    let unfiltered = list(&app, &session, &heap, "tag=").await?;

    // Assert
    expect_that!(filtered.body["hidden_count"], eq(&json!(1)));
    expect_that!(unfiltered.status, eq(StatusCode::OK));
    expect_that!(unfiltered.body["hidden_count"], eq(&json!(2)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_list_counts_what_the_filters_leave_out_and_what_is_in_progress() -> Result<()> {
    // Arrange: an open, an in-progress and a blocked item, and a small open one, which the filter keeps alone.
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    one_of_each_state(&app, &session, &heap).await?;
    add(&app, &session, &heap, json!({ "title": "Small", "effort": "s" })).await?;

    // Act
    let unfiltered = list(&app, &session, &heap, "").await?;
    let filtered = list(&app, &session, &heap, "effort=s").await?;
    let in_progress_hidden = list(&app, &session, &heap, "effort=s&in_progress=hidden").await?;

    // Assert: blocked is hidden by default, so the view lists three items without its filters.
    expect_that!(unfiltered.body["unfiltered_count"], eq(&json!(3)));
    expect_that!(unfiltered.body["in_progress_count"], eq(&json!(1)));
    expect_that!(titles(&filtered.body["ranked"]), elements_are![eq("Small")]);
    expect_that!(filtered.body["unfiltered_count"], eq(&json!(3)));
    expect_that!(filtered.body["in_progress_count"], eq(&json!(1)));
    // Hiding a state takes its items out of the total, but not out of the in-progress count.
    expect_that!(in_progress_hidden.body["unfiltered_count"], eq(&json!(2)));
    expect_that!(in_progress_hidden.body["in_progress_count"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn malformed_list_values_are_bad_requests() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;

    for query in [
        "effort=xs",
        "impact=s,huge",
        "need=urgent",
        "tag=not-a-uuid",
        "blocked=collapsed",
    ] {
        // Act
        let response = list(&app, &session, &heap, query).await?;

        // Assert
        expect_that!(response.status, eq(StatusCode::BAD_REQUEST), "{query}");
        expect_that!(response.body["code"], eq(&json!("invalid_query")), "{query}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_non_member_filtering_by_a_tag_of_the_heap_gets_not_found() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (owner, heap) = app.register("ada@example.test").await?;
    let infra = app.new_tag_id(&owner, &heap, "infra").await?;
    let (stranger, _) = app.register("eve@example.test").await?;

    // Act
    let response = list(&app, &stranger, &heap, &format!("tag={infra}")).await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

/// Sends the item to an agent with `reach`.
async fn send_to_agent(app: &TestApp, session: &str, item: &str, reach: &str) -> Result<()> {
    let sent = app
        .send(
            Method::POST,
            &format!("{}/turn", app.item_url(item).await?),
            Some(session),
            Some(json!({ "reach": reach, "accept_heap": true })),
        )
        .await?;
    anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
    Ok(())
}

/// A note with a context, so an agent may take it.
async fn note(app: &TestApp, session: &str, heap: &str, title: &str) -> Result<String> {
    add(
        app,
        session,
        heap,
        json!({ "title": title, "description": "Everything is a mess." }),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn the_agent_filter_keeps_items_with_an_agent_that_is_queued_or_running() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let sent = note(&app, &session, &heap, "Sent").await?;
    note(&app, &session, &heap, "Unsent").await?;
    send_to_agent(&app, &session, &sent, "one").await?;

    // Act
    let queued = list(&app, &session, &heap, "agent=queued").await?;
    let none = list(&app, &session, &heap, "agent=none").await?;
    let unknown = list(&app, &session, &heap, "agent=asleep").await?;

    // Assert
    expect_that!(titles(&queued.body["ranked"]), elements_are![eq("Sent")]);
    expect_that!(queued.body["ranked"][0]["item"]["agent_state"], eq(&json!("queued")));
    expect_that!(titles(&none.body["ranked"]), elements_are![eq("Unsent")]);
    expect_that!(unknown.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_claimed_item_is_running_and_no_longer_queued() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    app.accept_heap(&session, &heap).await?;
    let sent = note(&app, &session, &heap, "Sent").await?;
    send_to_agent(&app, &session, &sent, "one").await?;
    let heap_url = app.heap_url(&heap).await?;
    let claimed = app
        .send(
            Method::POST,
            "/api/v1/work/runs",
            Some(&session),
            Some(json!({ "heaps": [heap_url.replace("/api/v1/teams/", "").replace("/heaps/", "/")] })),
        )
        .await?;
    anyhow::ensure!(claimed.status == StatusCode::CREATED, "claim failed: {}", claimed.body);

    // Act
    let running = list(&app, &session, &heap, "agent=running").await?;
    let queued = list(&app, &session, &heap, "agent=queued").await?;

    // Assert
    expect_that!(titles(&running.body["ranked"]), elements_are![eq("Sent")]);
    expect_that!(running.body["ranked"][0]["item"]["agent_state"], eq(&json!("running")));
    expect_that!(titles(&queued.body["ranked"]), is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn going_to_done_matches_a_note_sent_all_the_way() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let sent = note(&app, &session, &heap, "Sent").await?;
    send_to_agent(&app, &session, &sent, "all_the_way").await?;

    // Act
    let done = list(&app, &session, &heap, "going_to=done").await?;
    let with_context = list(&app, &session, &heap, "going_to=with_context").await?;

    // Assert
    expect_that!(titles(&done.body["ranked"]), elements_are![eq("Sent")]);
    expect_that!(titles(&with_context.body["ranked"]), is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_open_question_makes_the_item_wait_and_a_blocked_item_with_a_turn_is_held() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let asked = note(&app, &session, &heap, "Asked").await?;
    let blocked = note(&app, &session, &heap, "Blocked").await?;
    send_to_agent(&app, &session, &asked, "one").await?;
    send_to_agent(&app, &session, &blocked, "one").await?;
    move_to(&app, &session, &blocked, "blocked").await?;
    let question = app
        .send(
            Method::POST,
            &format!("{}/questions", app.item_url(&asked).await?),
            Some(&session),
            Some(json!({ "kind": "question", "text": "Which CA?" })),
        )
        .await?;
    anyhow::ensure!(question.status == StatusCode::CREATED, "ask failed: {}", question.body);

    // Act
    let waits = list(&app, &session, &heap, "agent=waits").await?;
    let queued = list(&app, &session, &heap, "agent=queued").await?;
    let queued_with_blocked = list(&app, &session, &heap, "agent=queued&blocked=shown").await?;
    let held = list(&app, &session, &heap, "agent=blocked&blocked=shown").await?;

    // Assert
    expect_that!(titles(&waits.body["ranked"]), elements_are![eq("Asked")]);
    expect_that!(waits.body["ranked"][0]["item"]["agent_state"], eq(&json!("waits")));
    expect_that!(titles(&queued.body["ranked"]), is_empty());
    expect_that!(titles(&queued_with_blocked.body["blocked"]), is_empty());
    expect_that!(titles(&held.body["blocked"]), elements_are![eq("Blocked")]);
    expect_that!(held.body["blocked"][0]["item"]["agent_state"], eq(&json!("blocked")));
    Ok(())
}
