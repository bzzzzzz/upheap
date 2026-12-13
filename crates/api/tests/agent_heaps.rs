//! A person's agent heaps (`GET /me/agent-heaps`, `PUT` and `DELETE …/agent`): adding, taking out, which heaps show,
//! and the audit entries in the personal team.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::TestApp;
use domain::team::Role;
use googletest::prelude::*;
use serde_json::{Value, json};

/// A signed-in user with two heaps in one team: `first` ("shared") and `second` ("second").
struct Setup {
    app: TestApp,
    session: String,
    team: String,
    first: String,
    second: String,
}

async fn setup() -> Result<Setup> {
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let (team, first) = app.shared_heap(&session).await?;
    let team_url = app.team_url(&team).await?;
    let made = app
        .send(
            Method::POST,
            &format!("{team_url}/heaps"),
            Some(&session),
            Some(json!({ "name": "Second" })),
        )
        .await?;
    let second = made.body["id"].as_str().context("no heap id")?.to_owned();
    Ok(Setup {
        app,
        session,
        team,
        first,
        second,
    })
}

impl Setup {
    /// The heap IDs `GET /me/agent-heaps` lists, in its order.
    async fn listed(&self) -> Result<Vec<String>> {
        let got = self
            .app
            .send(Method::GET, "/api/v1/me/agent-heaps", Some(&self.session), None)
            .await?;
        anyhow::ensure!(got.status == StatusCode::OK, "list failed: {}", got.body);
        ids(&got.body)
    }

    async fn user_id(&self) -> Result<String> {
        let me = self
            .app
            .send(Method::GET, "/api/v1/me", Some(&self.session), None)
            .await?;
        Ok(me.body["user"]["id"].as_str().context("no user")?.to_owned())
    }

    /// The entries of `action` in the user's personal team, oldest first, as their diffs.
    async fn entries(&self, action: &str) -> Result<Vec<Value>> {
        Ok(self
            .app
            .audit_entries(&self.user_id().await?)
            .await?
            .into_iter()
            .filter(|(got, _)| got == action)
            .map(|(_, diff)| diff)
            .collect())
    }
}

async fn list(app: &TestApp, session: &str) -> Result<common::TestResponse> {
    app.send(Method::GET, "/api/v1/me/agent-heaps", Some(session), None)
        .await
}

fn ids(body: &Value) -> Result<Vec<String>> {
    body["heaps"]
        .as_array()
        .context("no heaps")?
        .iter()
        .map(|heap| Ok(heap["id"].as_str().context("no id")?.to_owned()))
        .collect()
}

#[gtest]
#[tokio::test]
async fn a_new_persons_set_is_empty() -> Result<()> {
    let s = setup().await?;

    expect_that!(s.listed().await?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn accepting_a_heap_lists_it_and_accepting_again_changes_nothing() -> Result<()> {
    // Arrange
    let s = setup().await?;

    // Act
    let added = s.app.accept_heap(&s.session, &s.first).await?;
    let again = s.app.accept_heap(&s.session, &s.first).await?;

    // Assert
    expect_that!(added.status, eq(StatusCode::OK));
    expect_that!(added.body["changed"], eq(&json!(true)));
    expect_that!(ids(&added.body)?, elements_are![eq(&s.first)]);
    expect_that!(added.body["heaps"][0]["team_slug"], eq(&json!("shared")));
    expect_that!(again.status, eq(StatusCode::OK));
    expect_that!(again.body["changed"], eq(&json!(false)));
    expect_that!(ids(&again.body)?, elements_are![eq(&s.first)]);
    expect_that!(s.listed().await?, elements_are![eq(&s.first)]);
    expect_that!(
        s.entries("agent_heap_added").await?,
        elements_are![eq(&json!({ "heap_id": { "before": null, "after": s.first } }))]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_entry_is_in_the_personal_teams_log_and_not_the_heaps_team() -> Result<()> {
    // Arrange
    let s = setup().await?;

    // Act
    s.app.accept_heap(&s.session, &s.first).await?;

    // Assert
    expect_that!(s.entries("agent_heap_added").await?.len(), eq(1));
    let team_log = s.app.audit_entries(&s.team).await?;
    expect_that!(
        team_log.iter().any(|(action, _)| action == "agent_heap_added"),
        eq(false)
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_set_is_ordered_by_team_slug_then_heap_slug() -> Result<()> {
    // Arrange
    let s = setup().await?;

    // Act
    s.app.accept_heap(&s.session, &s.first).await?;
    s.app.accept_heap(&s.session, &s.second).await?;

    // Assert
    expect_that!(s.listed().await?, elements_are![eq(&s.second), eq(&s.first)]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_a_heap_takes_it_out_and_leaving_again_changes_nothing() -> Result<()> {
    // Arrange
    let s = setup().await?;
    s.app.accept_heap(&s.session, &s.first).await?;

    // Act
    let left = s.app.leave_heap(&s.session, &s.first).await?;
    let again = s.app.leave_heap(&s.session, &s.first).await?;

    // Assert
    expect_that!(left.status, eq(StatusCode::OK));
    expect_that!(left.body["changed"], eq(&json!(true)));
    expect_that!(ids(&left.body)?, is_empty());
    expect_that!(again.status, eq(StatusCode::OK));
    expect_that!(again.body["changed"], eq(&json!(false)));
    expect_that!(s.listed().await?, is_empty());
    expect_that!(
        s.entries("agent_heap_removed").await?,
        elements_are![eq(&json!({ "heap_id": { "before": s.first, "after": null } }))]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_a_heap_that_was_never_added_changes_nothing() -> Result<()> {
    let s = setup().await?;

    let left = s.app.leave_heap(&s.session, &s.second).await?;

    expect_that!(left.body["changed"], eq(&json!(false)));
    expect_that!(s.entries("agent_heap_removed").await?, is_empty());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn accepting_again_after_leaving_brings_the_heap_back_with_a_second_entry() -> Result<()> {
    // Arrange
    let s = setup().await?;
    s.app.accept_heap(&s.session, &s.first).await?;
    s.app.leave_heap(&s.session, &s.first).await?;

    // Act
    let back = s.app.accept_heap(&s.session, &s.first).await?;

    // Assert
    expect_that!(back.body["changed"], eq(&json!(true)));
    expect_that!(s.listed().await?, elements_are![eq(&s.first)]);
    expect_that!(s.entries("agent_heap_added").await?.len(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_of_a_team_the_caller_is_not_in_is_not_found() -> Result<()> {
    // Arrange
    let s = setup().await?;
    let (outsider, _) = s.app.register("eve@example.test").await?;

    // Act
    let put = s.app.accept_heap(&outsider, &s.first).await?;
    let delete = s.app.leave_heap(&outsider, &s.first).await?;

    // Assert
    expect_that!(put.status, eq(StatusCode::NOT_FOUND));
    expect_that!(delete.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_heap_of_a_team_the_person_left_is_no_longer_listed() -> Result<()> {
    // Arrange
    let s = setup().await?;
    let (grace, _) = s.app.register("grace@example.test").await?;
    let me = s.app.send(Method::GET, "/api/v1/me", Some(&grace), None).await?;
    let grace_id = me.body["user"]["id"].as_str().context("no user")?.to_owned();
    s.app.add_member(&s.team, &grace_id, Role::Member).await?;
    s.app.accept_heap(&grace, &s.first).await?;
    let before = ids(&list(&s.app, &grace).await?.body)?;

    // Act
    let left = s
        .app
        .send(
            Method::POST,
            &format!("{}/leave", s.app.team_url(&s.team).await?),
            Some(&grace),
            None,
        )
        .await?;

    // Assert
    expect_that!(left.status, eq(StatusCode::NO_CONTENT));
    expect_that!(before, elements_are![eq(&s.first)]);
    expect_that!(ids(&list(&s.app, &grace).await?.body)?, is_empty());
    Ok(())
}

impl Setup {
    /// Adds an item to `first` as `session` and sends it, adding the heap to that person's set as it goes.
    async fn send_one(&self, session: &str, title: &str) -> Result<()> {
        let item = self
            .app
            .new_item(session, &self.first, json!({ "title": title, "description": "Why" }))
            .await?;
        let key = item["key"].as_str().context("no key")?;
        let path = format!("{}/items/{key}/turn", self.app.heap_url(&self.first).await?);
        let sent = self
            .app
            .send(
                Method::POST,
                &path,
                Some(session),
                Some(json!({ "reach": "one", "accept_heap": true })),
            )
            .await?;
        anyhow::ensure!(sent.status == StatusCode::CREATED, "send failed: {}", sent.body);
        Ok(())
    }

    async fn held(&self, session: &str) -> Result<Value> {
        Ok(list(&self.app, session).await?.body["heaps"][0]["held"].clone())
    }
}

#[gtest]
#[tokio::test]
async fn held_counts_the_callers_open_turns_in_the_heap_and_not_a_teammates() -> Result<()> {
    // Arrange
    let s = setup().await?;
    let (grace, _) = s.app.register("grace@example.test").await?;
    let me = s.app.send(Method::GET, "/api/v1/me", Some(&grace), None).await?;
    let grace_id = me.body["user"]["id"].as_str().context("no user")?.to_owned();
    s.app.add_member(&s.team, &grace_id, Role::Member).await?;
    s.app.accept_heap(&s.session, &s.first).await?;
    let nothing_sent = s.held(&s.session).await?;

    // Act
    s.send_one(&s.session, "Rotate the certs").await?;
    s.send_one(&s.session, "Update the footer").await?;
    s.send_one(&grace, "Fix the header").await?;

    // Assert
    expect_that!(nothing_sent, eq(&json!(0)));
    expect_that!(s.held(&s.session).await?, eq(&json!(2)));
    expect_that!(s.held(&grace).await?, eq(&json!(1)));
    Ok(())
}
