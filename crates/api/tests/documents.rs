//! Documents of an item: publishing, versions, reading, and who may.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

const FIRST: &str = "# Plan\n\nFirst paragraph.\n\n- one\n- two\n\n```mermaid\ngraph TD; A-->B\n```\n";

/// Registers a user and makes an open note in their heap. Returns the app, the session, the heap and the item's key.
async fn note() -> Result<(TestApp, String, String, String)> {
    let app = TestApp::start().await?;
    let (session, heap) = app.register("ada@example.test").await?;
    let item = app
        .new_item(&session, &heap, json!({ "title": "Rotate the certs" }))
        .await?;
    let key = item["key"].as_str().context("no key")?.to_owned();
    Ok((app, session, heap, key))
}

async fn documents_path(app: &TestApp, heap: &str, key: &str) -> Result<String> {
    Ok(format!("{}/items/{key}/documents", app.heap_url(heap).await?))
}

async fn publish(app: &TestApp, session: &str, path: &str, title: &str, source: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        path,
        Some(session),
        Some(json!({ "title": title, "source": source })),
    )
    .await
}

async fn get(app: &TestApp, session: &str, path: &str) -> Result<TestResponse> {
    app.send(Method::GET, path, Some(session), None).await
}

fn keys(version: &Value) -> Vec<String> {
    version["blocks"]
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block["key"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn a_document_is_published_as_version_one_with_its_blocks() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;

    // Act
    let first = publish(&app, &session, &path, "  The plan ", FIRST).await?;
    let second = publish(&app, &session, &path, "Another", "Just text.\n").await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::CREATED));
    expect_that!(first.body["document"]["number"], eq(&json!(1)));
    expect_that!(first.body["number"], eq(&json!(1)));
    expect_that!(first.body["title"], eq(&json!("The plan")));
    expect_that!(first.body["source"], eq(&json!(FIRST)));
    expect_that!(first.body["created_by"]["display_name"], eq(&json!("Tester")));
    expect_that!(first.body["run_id"], eq(&Value::Null));
    expect_that!(first.body["created_label"].is_string(), eq(true));
    let kinds: Vec<&str> = first.body["blocks"]
        .as_array()
        .context("no blocks")?
        .iter()
        .filter_map(|block| block["kind"].as_str())
        .collect();
    expect_that!(
        kinds,
        elements_are![eq(&"heading"), eq(&"paragraph"), eq(&"list"), eq(&"mermaid")]
    );
    expect_that!(first.body["blocks"][1]["text"], eq(&json!("First paragraph.\n")));
    expect_that!(first.body["blocks"][0]["key"].as_str().map(str::len), some(eq(12)));
    expect_that!(second.status, eq(StatusCode::CREATED));
    expect_that!(second.body["document"]["number"], eq(&json!(2)));
    expect_that!(second.body["number"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unchanged_blocks_keep_their_key_across_versions() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let v1 = publish(&app, &session, &path, "Plan", "One.\n\nTwo.\n\nThree.\n").await?;

    // Act
    let v2 = publish(
        &app,
        &session,
        &format!("{path}/1/versions"),
        "Plan",
        "One.\n\nTwo, edited.\n\nThree.\n",
    )
    .await?;
    let v3 = publish(
        &app,
        &session,
        &format!("{path}/1/versions"),
        "Plan v3",
        "One.\n\nTwo, edited.\n\nThree.\n\nFour.\n",
    )
    .await?;
    let latest = get(&app, &session, &format!("{path}/1")).await?;
    let first = get(&app, &session, &format!("{path}/1?version=1")).await?;

    // Assert
    expect_that!(v2.status, eq(StatusCode::CREATED));
    expect_that!(v2.body["number"], eq(&json!(2)));
    expect_that!(v3.body["number"], eq(&json!(3)));
    let (k1, k2, k3) = (keys(&v1.body), keys(&v2.body), keys(&v3.body));
    expect_that!(k2[0], eq(&k1[0]));
    expect_that!(k2[1], not(eq(&k1[1])));
    expect_that!(k2[2], eq(&k1[2]));
    expect_that!(k3[..3], eq(&k2[..]));
    expect_that!(k3.len(), eq(4));
    expect_that!(latest.status, eq(StatusCode::OK));
    expect_that!(latest.body, eq(&v3.body));
    // The versions the document has grow; the version itself doesn't change.
    for field in ["number", "title", "source", "blocks", "created_at"] {
        expect_that!(first.body[field], eq(&v1.body[field]));
    }
    let numbers: Vec<&Value> = latest.body["document"]["versions"]
        .as_array()
        .context("no versions")?
        .iter()
        .map(|version| &version["number"])
        .collect();
    expect_that!(numbers, elements_are![eq(&&json!(1)), eq(&&json!(2)), eq(&&json!(3))]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_list_has_every_document_with_its_version_summaries() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let empty = get(&app, &session, &path).await?;
    publish(&app, &session, &path, "First", "One.\n").await?;
    publish(&app, &session, &path, "Second", "Two.\n").await?;
    publish(
        &app,
        &session,
        &format!("{path}/1/versions"),
        "First again",
        "One, again.\n",
    )
    .await?;

    // Act
    let listed = get(&app, &session, &path).await?;

    // Assert
    expect_that!(empty.body, eq(&json!({ "documents": [] })));
    expect_that!(listed.status, eq(StatusCode::OK));
    let documents = listed.body["documents"].as_array().context("no documents")?;
    expect_that!(documents.len(), eq(2));
    expect_that!(documents[0]["number"], eq(&json!(1)));
    expect_that!(documents[0]["versions"][0]["title"], eq(&json!("First")));
    expect_that!(documents[0]["versions"][1]["title"], eq(&json!("First again")));
    expect_that!(
        documents[0]["versions"][1]["created_by"]["display_name"],
        eq(&json!("Tester"))
    );
    expect_that!(documents[0]["versions"][0].get("source"), none());
    expect_that!(documents[1]["number"], eq(&json!(2)));
    expect_that!(documents[1]["versions"].as_array().map(Vec::len), some(eq(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_item_carries_its_documents_and_the_list_rows_do_not() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let item_path = format!("{}/items/{key}", app.heap_url(&heap).await?);
    let fresh = get(&app, &session, &item_path).await?;
    publish(&app, &session, &path, "First", "One.\n").await?;
    publish(&app, &session, &path, "Second", "Two.\n").await?;
    publish(
        &app,
        &session,
        &format!("{path}/1/versions"),
        "First again",
        "One, again.\n",
    )
    .await?;

    // Act
    let item = get(&app, &session, &item_path).await?;
    let listed = get(&app, &session, &format!("{}/items", app.heap_url(&heap).await?)).await?;

    // Assert
    expect_that!(fresh.body["documents"], eq(&json!([])));
    let documents = item.body["documents"].as_array().context("no documents")?;
    expect_that!(documents.len(), eq(2));
    expect_that!(documents[0]["number"], eq(&json!(1)));
    expect_that!(documents[0]["versions"][0]["title"], eq(&json!("First")));
    expect_that!(documents[0]["versions"][1]["title"], eq(&json!("First again")));
    expect_that!(documents[1]["versions"].as_array().map(Vec::len), some(eq(1)));
    let rows = listed.body["ranked"].as_array().context("no rows")?;
    expect_that!(rows.is_empty(), eq(false));
    for row in rows {
        expect_that!(row["item"]["documents"], eq(&Value::Null));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn bad_input_is_refused_and_unknown_things_are_not_found() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", "One.\n").await?;

    // Act
    let image = publish(&app, &session, &path, "Plan", "Look: ![a](x.png)\n").await?;
    let blank = publish(&app, &session, &path, "Plan", " \n").await?;
    let untitled = publish(&app, &session, &path, " ", "One.\n").await?;
    let unknown_field = app
        .send(
            Method::POST,
            &path,
            Some(&session),
            Some(json!({ "title": "T", "source": "One.\n", "extra": 1 })),
        )
        .await?;
    let no_document = get(&app, &session, &format!("{path}/9")).await?;
    let too_big = get(&app, &session, &format!("{path}/3000000000")).await?;
    let not_a_number = get(&app, &session, &format!("{path}/abc")).await?;
    let no_version = get(&app, &session, &format!("{path}/1?version=9")).await?;
    let zero_version = get(&app, &session, &format!("{path}/1?version=0")).await?;
    let publish_on_none = publish(&app, &session, &format!("{path}/9/versions"), "T", "One.\n").await?;

    // Assert
    expect_that!(image.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(image.body["field"], eq(&json!("source")));
    expect_that!(image.body["code"], eq(&json!("images_not_supported")));
    expect_that!(blank.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(blank.body["field"], eq(&json!("source")));
    expect_that!(blank.body["code"], eq(&json!("field_empty")));
    expect_that!(untitled.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(untitled.body["field"], eq(&json!("title")));
    expect_that!(unknown_field.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(no_document.status, eq(StatusCode::NOT_FOUND));
    expect_that!(too_big.status, eq(StatusCode::NOT_FOUND));
    expect_that!(not_a_number.status, eq(StatusCode::NOT_FOUND));
    expect_that!(no_version.status, eq(StatusCode::NOT_FOUND));
    expect_that!(zero_version.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(publish_on_none.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn publishing_in_an_archived_heap_is_refused_and_reading_still_works() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", "One.\n").await?;
    app.set_heap_archived(&heap, true).await?;

    // Act
    let refused = publish(&app, &session, &path, "Plan", "Two.\n").await?;
    let read = get(&app, &session, &format!("{path}/1")).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(refused.body["code"], eq(&json!("heap_archived")));
    expect_that!(read.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn each_publish_writes_an_audit_entry_with_the_document_and_version() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let item = app
        .send(Method::GET, &path.replace("/documents", ""), Some(&session), None)
        .await?;
    let id = item.body["id"].as_str().context("no id")?.to_owned();
    app.clock.advance(domain::Duration::from_millis(1));

    // Act
    publish(&app, &session, &path, "Plan", "One.\n").await?;
    app.clock.advance(domain::Duration::from_millis(1));
    publish(&app, &session, &format!("{path}/1/versions"), "Plan 2", "Two.\n").await?;
    let entries = app.audit_entries(&id).await?;
    let history = app
        .send(
            Method::GET,
            &format!("{}/audit?entity_id={id}", app.heap_url(&heap).await?),
            Some(&session),
            None,
        )
        .await?;

    // Assert
    let actions: Vec<&str> = entries.iter().map(|(action, _)| action.as_str()).collect();
    expect_that!(
        actions,
        elements_are![
            eq(&"item_created"),
            eq(&"document_published"),
            eq(&"document_published")
        ]
    );
    expect_that!(
        entries[1].1,
        eq(&json!({ "document": 1, "document_version": 1, "title": "Plan" }))
    );
    expect_that!(
        entries[2].1,
        eq(&json!({ "document": 1, "document_version": 2, "title": "Plan 2" }))
    );
    expect_that!(
        history.body["entries"][0]["phrase"],
        eq(&json!("published a document on"))
    );
    expect_that!(history.body["entries"][0]["changes"][0]["after"], eq(&json!("d1")));
    Ok(())
}

/// Sends the note to an agent and claims it in a run. Returns the run's ID.
async fn claim_run(app: &TestApp, session: &str, heap: &str, key: &str) -> Result<String> {
    app.accept_heap(session, heap).await?;
    let sent = app
        .send(
            Method::POST,
            &format!("{}/items/{key}/turn", app.heap_url(heap).await?),
            Some(session),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    assert_that!(sent.status, eq(StatusCode::CREATED));
    let heap_ref = app
        .heap_url(heap)
        .await?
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
    assert_that!(claimed.status, eq(StatusCode::CREATED));
    Ok(claimed.body["run"]["id"].as_str().context("no run")?.to_owned())
}

/// Publishes in `run`, as the CLI does.
async fn send(app: &TestApp, session: &str, run: &str, path: &str, body: Value) -> Result<TestResponse> {
    app.send_with(
        Method::POST,
        path,
        Some(session),
        Some(body),
        &[CSRF, ("upheap-run", run)],
    )
    .await
}

#[gtest]
#[tokio::test]
async fn a_run_publishes_on_its_own_item_only() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let other = app
        .new_item(&session, &heap, json!({ "title": "Another item" }))
        .await?;
    let other_key = other["key"].as_str().context("no key")?.to_owned();
    let run = claim_run(&app, &session, &heap, &key).await?;
    let path = documents_path(&app, &heap, &key).await?;
    // Act
    let own = send(
        &app,
        &session,
        &run,
        &path,
        json!({ "title": "Plan", "source": "One.\n" }),
    )
    .await?;
    let own_version = send(
        &app,
        &session,
        &run,
        &format!("{path}/1/versions"),
        json!({ "title": "Plan", "source": "Two.\n" }),
    )
    .await?;
    let elsewhere = send(
        &app,
        &session,
        &run,
        &documents_path(&app, &heap, &other_key).await?,
        json!({ "title": "Plan", "source": "One.\n" }),
    )
    .await?;
    let read = get(&app, &session, &format!("{path}/1?version=1")).await?;
    let by_person = publish(&app, &session, &format!("{path}/1/versions"), "Plan", "Three.\n").await?;

    // Assert
    expect_that!(own.status, eq(StatusCode::CREATED));
    expect_that!(own.body["run_id"], eq(&json!(run)));
    expect_that!(own_version.status, eq(StatusCode::CREATED));
    expect_that!(own_version.body["run_id"], eq(&json!(run)));
    expect_that!(elsewhere.body["code"], eq(&json!("run_wrong_item")));
    expect_that!(read.body["run_id"], eq(&json!(run)));
    expect_that!(by_person.body["run_id"], eq(&Value::Null));
    Ok(())
}
