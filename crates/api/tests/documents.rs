//! Documents of an item: publishing, versions, reading, and who may.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};
use service::{DocumentLimits, Settings};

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

const BLOCKS_V1: &str = "Block A.\n\nBlock B.\n";
const BLOCKS_V2: &str = "Block A.\n\nBlock B, edited.\n";

async fn post(app: &TestApp, session: &str, path: &str, body: Value) -> Result<TestResponse> {
    app.send(Method::POST, path, Some(session), Some(body)).await
}

#[gtest]
#[tokio::test]
async fn comments_make_threads_and_a_reply_to_a_reply_joins_the_root_thread() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let v1 = publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    let block_a = keys(&v1.body)[0].clone();
    let comments = format!("{path}/1/comments");

    // Act
    let on_block = post(&app, &session, &comments, json!({ "body": " On A ", "block": block_a })).await?;
    let on_document = post(&app, &session, &comments, json!({ "body": "Overall" })).await?;
    let reply = post(
        &app,
        &session,
        &format!("{comments}/1/replies"),
        json!({ "body": "Agreed" }),
    )
    .await?;
    let reply_to_reply = post(
        &app,
        &session,
        &format!("{comments}/3/replies"),
        json!({ "body": "Done" }),
    )
    .await?;
    let listed = get(&app, &session, &comments).await?;

    // Assert
    expect_that!(on_block.status, eq(StatusCode::CREATED));
    expect_that!(on_block.body["comments"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(on_document.body["comments"].as_array().map(Vec::len), some(eq(2)));
    expect_that!(reply.status, eq(StatusCode::CREATED));
    expect_that!(reply_to_reply.status, eq(StatusCode::CREATED));
    expect_that!(listed.status, eq(StatusCode::OK));
    expect_that!(listed.body["comments"], eq(&reply_to_reply.body["comments"]));
    expect_that!(on_block.body["added"], eq(&json!(1)));
    expect_that!(on_document.body["added"], eq(&json!(2)));
    expect_that!(reply.body["added"], eq(&json!(3)));
    expect_that!(reply_to_reply.body["added"], eq(&json!(4)));
    let all = listed.body["comments"].as_array().context("no comments")?;
    expect_that!(all.len(), eq(4));
    expect_that!(all[0]["number"], eq(&json!(1)));
    expect_that!(all[0]["body"], eq(&json!("On A")));
    expect_that!(all[0]["block"], eq(&json!(block_a)));
    expect_that!(all[0]["block_text"], eq(&json!("Block A.\n")));
    expect_that!(all[0]["version"], eq(&json!(1)));
    expect_that!(all[0]["reply_to"], eq(&Value::Null));
    expect_that!(all[0]["created_by"]["display_name"], eq(&json!("Tester")));
    expect_that!(all[0]["created_label"].is_string(), eq(true));
    expect_that!(all[0]["run_id"], eq(&Value::Null));
    expect_that!(all[1]["block"], eq(&Value::Null));
    expect_that!(all[1]["block_text"], eq(&Value::Null));
    expect_that!(all[2]["reply_to"], eq(&json!(1)));
    expect_that!(all[2]["block"], eq(&Value::Null));
    expect_that!(all[3]["reply_to"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_comment_stays_on_its_version_and_its_block_key_is_on_the_next_when_unchanged() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let v1 = publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    let v2 = publish(&app, &session, &format!("{path}/1/versions"), "Plan", BLOCKS_V2).await?;
    let (v1_keys, v2_keys) = (keys(&v1.body), keys(&v2.body));
    let comments = format!("{path}/1/comments");

    // Act
    let on_a = post(
        &app,
        &session,
        &comments,
        json!({ "body": "On A", "version": 1, "block": v1_keys[0] }),
    )
    .await?;
    let on_b = post(
        &app,
        &session,
        &comments,
        json!({ "body": "On B", "version": 1, "block": v1_keys[1] }),
    )
    .await?;
    let on_latest = post(
        &app,
        &session,
        &comments,
        json!({ "body": "Latest", "block": v2_keys[1] }),
    )
    .await?;

    // Assert
    expect_that!(on_a.status, eq(StatusCode::CREATED));
    expect_that!(on_b.status, eq(StatusCode::CREATED));
    let all = on_latest.body["comments"].as_array().context("no comments")?;
    expect_that!(all[0]["block"], eq(&json!(v1_keys[0])));
    expect_that!(v2_keys.contains(&v1_keys[0]), eq(true));
    expect_that!(all[1]["block"], eq(&json!(v1_keys[1])));
    expect_that!(v2_keys.contains(&v1_keys[1]), eq(false));
    expect_that!(all[1]["block_text"], eq(&json!("Block B.\n")));
    expect_that!(all[2]["version"], eq(&json!(2)));
    expect_that!(all[2]["block_text"], eq(&json!("Block B, edited.\n")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn bad_comments_are_refused_and_unknown_things_are_not_found() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let v1 = publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    let comments = format!("{path}/1/comments");
    post(&app, &session, &comments, json!({ "body": "First" })).await?;

    // Act
    let unknown_version = post(&app, &session, &comments, json!({ "body": "x", "version": 5 })).await?;
    let unknown_block = post(&app, &session, &comments, json!({ "body": "x", "block": "nope" })).await?;
    let block_of_nothing = post(
        &app,
        &session,
        &comments,
        json!({ "body": "x", "version": 1, "block": "" }),
    )
    .await?;
    let blank = post(&app, &session, &comments, json!({ "body": "  " })).await?;
    let no_comment = post(
        &app,
        &session,
        &format!("{comments}/99/replies"),
        json!({ "body": "x" }),
    )
    .await?;
    let no_document = post(&app, &session, &format!("{path}/7/comments"), json!({ "body": "x" })).await?;
    let list_no_document = get(&app, &session, &format!("{path}/7/comments")).await?;

    // Assert
    expect_that!(unknown_version.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(unknown_version.body["field"], eq(&json!("version")));
    expect_that!(unknown_version.body["code"], eq(&json!("unknown_version")));
    expect_that!(unknown_block.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(unknown_block.body["field"], eq(&json!("block")));
    expect_that!(unknown_block.body["code"], eq(&json!("unknown_block")));
    expect_that!(block_of_nothing.body["code"], eq(&json!("unknown_block")));
    expect_that!(blank.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(blank.body["field"], eq(&json!("body")));
    expect_that!(no_comment.status, eq(StatusCode::NOT_FOUND));
    expect_that!(no_document.status, eq(StatusCode::NOT_FOUND));
    expect_that!(list_no_document.status, eq(StatusCode::NOT_FOUND));
    expect_that!(keys(&v1.body).len(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_document_counts_its_comments_and_those_since_its_latest_version() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let item_path = format!("{}/items/{key}", app.heap_url(&heap).await?);
    publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    app.clock.advance(domain::Duration::from_millis(1));
    let comments = format!("{path}/1/comments");
    post(&app, &session, &comments, json!({ "body": "One" })).await?;
    post(
        &app,
        &session,
        &format!("{comments}/1/replies"),
        json!({ "body": "Two" }),
    )
    .await?;
    let before = get(&app, &session, &item_path).await?;
    app.clock.advance(domain::Duration::from_millis(1));

    // Act
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", BLOCKS_V2).await?;
    app.clock.advance(domain::Duration::from_millis(1));
    post(&app, &session, &comments, json!({ "body": "Three" })).await?;
    let after = get(&app, &session, &item_path).await?;
    let version = get(&app, &session, &format!("{path}/1?version=1")).await?;
    let listed = get(&app, &session, &path).await?;

    // Assert
    expect_that!(before.body["documents"][0]["comments"], eq(&json!(2)));
    expect_that!(before.body["documents"][0]["new_comments"], eq(&json!(2)));
    expect_that!(after.body["documents"][0]["comments"], eq(&json!(3)));
    expect_that!(after.body["documents"][0]["new_comments"], eq(&json!(1)));
    expect_that!(version.body["document"]["comments"], eq(&json!(3)));
    expect_that!(version.body["document"]["new_comments"], eq(&json!(1)));
    expect_that!(listed.body["documents"][0]["comments"], eq(&json!(3)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_comments_on_its_own_item_and_each_comment_writes_an_audit_entry() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let v1 = publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    let block = keys(&v1.body)[0].clone();
    let item = get(&app, &session, &path.replace("/documents", "")).await?;
    let id = item.body["id"].as_str().context("no id")?.to_owned();
    let run = claim_run(&app, &session, &heap, &key).await?;
    let comments = format!("{path}/1/comments");

    // Act
    let by_run = send(
        &app,
        &session,
        &run,
        &comments,
        json!({ "body": "Agent", "block": block }),
    )
    .await?;
    let by_person = post(&app, &session, &comments, json!({ "body": "Person" })).await?;
    let entries = app.audit_entries(&id).await?;

    // Assert
    expect_that!(by_run.status, eq(StatusCode::CREATED));
    expect_that!(by_run.body["comments"][0]["run_id"], eq(&json!(run)));
    expect_that!(by_person.body["comments"][1]["run_id"], eq(&Value::Null));
    let comment_entries: Vec<&Value> = entries
        .iter()
        .filter(|(action, _)| action == "document_comment_added")
        .map(|(_, fields)| fields)
        .collect();
    expect_that!(comment_entries.len(), eq(2));
    expect_that!(
        comment_entries[0],
        eq(&json!({ "document": 1, "comment": 1, "document_version": 1, "key": block }))
    );
    expect_that!(
        comment_entries[1],
        eq(&json!({ "document": 1, "comment": 2, "document_version": 1 }))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn comments_since_a_version_are_the_threads_with_a_comment_made_since_it_was_published() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", BLOCKS_V1).await?;
    let comments = format!("{path}/1/comments");
    post(&app, &session, &comments, json!({ "body": "Before v2" })).await?;
    post(&app, &session, &comments, json!({ "body": "Old thread" })).await?;
    app.clock.advance(domain::Duration::from_millis(1));
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", BLOCKS_V2).await?;
    app.clock.advance(domain::Duration::from_millis(1));
    // A reply makes its whole thread new, and a comment on the stale v1 is new too.
    post(
        &app,
        &session,
        &format!("{comments}/2/replies"),
        json!({ "body": "Reply" }),
    )
    .await?;
    post(&app, &session, &comments, json!({ "body": "Stale page", "version": 1 })).await?;

    // Act
    let since_2 = get(&app, &session, &format!("{comments}?since_version=2")).await?;
    let since_1 = get(&app, &session, &format!("{comments}?since_version=1")).await?;
    let unknown = get(&app, &session, &format!("{comments}?since_version=3")).await?;
    let zero = get(&app, &session, &format!("{comments}?since_version=0")).await?;

    // Assert
    expect_that!(since_2.status, eq(StatusCode::OK));
    let numbers: Vec<u64> = since_2.body["comments"]
        .as_array()
        .context("no comments")?
        .iter()
        .filter_map(|comment| comment["number"].as_u64())
        .collect();
    expect_that!(numbers, eq(&vec![2, 3, 4]));
    expect_that!(since_1.body["comments"].as_array().map(Vec::len), some(eq(4)));
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    expect_that!(zero.status, eq(StatusCode::BAD_REQUEST));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_comments_on_its_own_item_only() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let other = app
        .new_item(&session, &heap, json!({ "title": "Another item" }))
        .await?;
    let other_key = other["key"].as_str().context("no key")?.to_owned();
    let path = documents_path(&app, &heap, &key).await?;
    let other_path = documents_path(&app, &heap, &other_key).await?;
    publish(&app, &session, &path, "Plan", "One.\n").await?;
    publish(&app, &session, &other_path, "Plan", "One.\n").await?;
    let other_comments = format!("{other_path}/1/comments");
    post(&app, &session, &other_comments, json!({ "body": "First" })).await?;
    let run = claim_run(&app, &session, &heap, &key).await?;

    // Act
    let own = send(
        &app,
        &session,
        &run,
        &format!("{path}/1/comments"),
        json!({ "body": "Mine" }),
    )
    .await?;
    let comment = send(&app, &session, &run, &other_comments, json!({ "body": "Theirs" })).await?;
    let reply = send(
        &app,
        &session,
        &run,
        &format!("{other_comments}/1/replies"),
        json!({ "body": "Theirs" }),
    )
    .await?;

    // Assert
    expect_that!(own.status, eq(StatusCode::CREATED));
    expect_that!(own.body["comments"][0]["run_id"], eq(&json!(run)));
    expect_that!(comment.body["code"], eq(&json!("run_wrong_item")));
    expect_that!(reply.body["code"], eq(&json!("run_wrong_item")));
    Ok(())
}

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

async fn upload(app: &TestApp, session: &str, heap: &str, key: &str, bytes: &[u8]) -> Result<TestResponse> {
    app.send_bytes(
        Method::POST,
        &format!("{}/items/{key}/images", app.heap_url(heap).await?),
        Some(session),
        bytes.to_vec(),
        &[CSRF],
    )
    .await
}

#[gtest]
#[tokio::test]
async fn an_image_is_uploaded_once_and_the_same_bytes_answer_the_same() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;

    // Act
    let first = upload(&app, &session, &heap, &key, PNG).await?;
    let again = upload(&app, &session, &heap, &key, PNG).await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::CREATED));
    expect_that!(first.body["content_type"], eq(&json!("image/png")));
    let address = first.body["address"].as_str().context("no address")?;
    expect_that!(address.len(), eq("image:".len() + 64));
    expect_that!(again.status, eq(StatusCode::CREATED));
    expect_that!(again.body, eq(&first.body));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_svg_or_an_empty_body_is_not_an_image() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;

    // Act
    let svg = upload(
        &app,
        &session,
        &heap,
        &key,
        b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>",
    )
    .await?;
    let empty = upload(&app, &session, &heap, &key, b"").await?;

    // Assert
    for refused in [svg, empty] {
        expect_that!(refused.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
        expect_that!(refused.body["field"], eq(&json!("image")));
        expect_that!(refused.body["code"], eq(&json!("unsupported_image")));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_image_over_the_limit_is_too_large() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let app = app.with_settings(Settings {
        documents: DocumentLimits {
            image_max_bytes: PNG.len() as u64,
            max_images: 20,
            ..DocumentLimits::default()
        },
        ..Settings::default()
    });
    let mut over = PNG.to_vec();
    over.push(0);

    // Act
    let at_limit = upload(&app, &session, &heap, &key, PNG).await?;
    let too_large = upload(&app, &session, &heap, &key, &over).await?;

    // Assert
    expect_that!(at_limit.status, eq(StatusCode::CREATED));
    expect_that!(too_large.status, eq(StatusCode::PAYLOAD_TOO_LARGE));
    expect_that!(too_large.body["code"], eq(&json!("image_too_large")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_image_is_served_with_its_headers_to_a_session_without_a_csrf_header() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let address = upload(&app, &session, &heap, &key, PNG).await?.body["address"]
        .as_str()
        .context("no address")?
        .to_owned();
    let sha = address.strip_prefix("image:").context("scheme")?;
    let path = format!("{}/items/{key}/images/{sha}", app.heap_url(&heap).await?);

    // Act
    let read = app.send_with(Method::GET, &path, Some(&session), None, &[]).await?;
    let unknown = get(
        &app,
        &session,
        &format!("{}/items/{key}/images/{}", app.heap_url(&heap).await?, "0".repeat(64)),
    )
    .await?;
    let malformed = get(
        &app,
        &session,
        &format!("{}/items/{key}/images/nope", app.heap_url(&heap).await?),
    )
    .await?;

    // Assert
    expect_that!(read.status, eq(StatusCode::OK));
    expect_that!(read.raw, eq(&PNG.to_vec()));
    let header = |name: &str| read.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    expect_that!(header("content-type"), some(eq("image/png")));
    expect_that!(header("x-content-type-options"), some(eq("nosniff")));
    expect_that!(
        header("content-security-policy"),
        some(eq("default-src 'none'; sandbox"))
    );
    expect_that!(
        header("cache-control"),
        some(eq("private, max-age=31536000, immutable"))
    );
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    expect_that!(malformed.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_image_of_one_item_is_not_found_on_another() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let other = app.new_item(&session, &heap, json!({ "title": "Another" })).await?;
    let other_key = other["key"].as_str().context("no key")?;
    let address = upload(&app, &session, &heap, &key, PNG).await?.body["address"]
        .as_str()
        .context("no address")?
        .to_owned();

    // Act
    let read = get(
        &app,
        &session,
        &format!(
            "{}/items/{other_key}/images/{}",
            app.heap_url(&heap).await?,
            address.strip_prefix("image:").context("scheme")?
        ),
    )
    .await?;

    // Assert
    expect_that!(read.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_version_may_name_images_up_to_the_limit_and_a_source_up_to_a_megabyte() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let app = app.with_settings(Settings {
        documents: DocumentLimits {
            image_max_bytes: 1024,
            max_images: 2,
            ..DocumentLimits::default()
        },
        ..Settings::default()
    });
    let path = documents_path(&app, &heap, &key).await?;
    let mut addresses = Vec::new();
    for n in 1..=3 {
        let uploaded = upload(&app, &session, &heap, &key, &png_with(n)).await?;
        addresses.push(format!(
            "![a]({})",
            uploaded.body["address"].as_str().context("no address")?
        ));
    }
    let two = format!("{}\n\n{}\n\n{}\n", addresses[0], addresses[1], addresses[0]);
    let three = format!("{two}\n{}\n", addresses[2]);
    let huge = "a".repeat(1_048_577);

    // Act
    let within = publish(&app, &session, &path, "Plan", &two).await?;
    let over = publish(&app, &session, &path, "Plan", &three).await?;
    let too_long = publish(&app, &session, &path, "Plan", &huge).await?;

    // Assert
    expect_that!(within.status, eq(StatusCode::CREATED));
    expect_that!(over.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(over.body["field"], eq(&json!("source")));
    expect_that!(over.body["code"], eq(&json!("too_many_images")));
    expect_that!(too_long.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(too_long.body["field"], eq(&json!("source")));
    expect_that!(too_long.body["code"], eq(&json!("field_too_long")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_run_uploads_an_image_on_its_own_item_only() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let other = app.new_item(&session, &heap, json!({ "title": "Another" })).await?;
    let other_key = other["key"].as_str().context("no key")?.to_owned();
    let run = claim_run(&app, &session, &heap, &key).await?;
    let to = |key: String| {
        let app = &app;
        let heap = &heap;
        let session = &session;
        let run = &run;
        async move {
            app.send_bytes(
                Method::POST,
                &format!("{}/items/{key}/images", app.heap_url(heap).await?),
                Some(session),
                PNG.to_vec(),
                &[CSRF, ("upheap-run", run)],
            )
            .await
        }
    };

    // Act
    let own = to(key).await?;
    let elsewhere = to(other_key).await?;

    // Assert
    expect_that!(own.status, eq(StatusCode::CREATED));
    expect_that!(elsewhere.body["code"], eq(&json!("run_wrong_item")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_good_chart_is_a_chart_block_and_a_bad_one_is_refused() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let good = "```chart\n{\"type\":\"pie\",\"x\":\"a\",\"series\":[{\"field\":\"v\",\"label\":\"V\"}],\"data\":[{\"a\":\"x\",\"v\":1}]}\n```\n";
    let bad = format!("Text.\n\n{good}\n```chart\n{{\"type\":\"area\"}}\n```\n");

    // Act
    let published = publish(&app, &session, &path, "Charts", good).await?;
    let refused = publish(&app, &session, &path, "Charts", &bad).await?;

    // Assert
    expect_that!(published.status, eq(StatusCode::CREATED));
    expect_that!(published.body["blocks"][0]["kind"], eq(&json!("chart")));
    expect_that!(refused.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(refused.body["code"], eq(&json!("chart_invalid")));
    expect_that!(refused.body["field"], eq(&json!("source")));
    expect_that!(
        refused.body["title"].as_str(),
        some(starts_with(
            "chart at line 7: type \"area\" is not one of bar, line, pie"
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_html_block_is_served_as_a_sandboxed_page_and_nothing_else_is() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let source = "```rust\nlet x = 1;\n```\n\n```html\n<title>T</title><b>Hi</b>\n```\n";

    // Act
    let published = publish(&app, &session, &path, "Mockup", source).await?;
    let blocks = &published.body["blocks"];
    let code_key = blocks[0]["key"].as_str().context("code key")?;
    let frame_key = blocks[1]["key"].as_str().context("frame key")?;
    let block_path = |version: u32, key: &str| format!("{path}/1/versions/{version}/blocks/{key}");
    let in_frame = |key: &str, version: u32| {
        let path = block_path(version, key);
        let app = &app;
        let session = &session;
        async move {
            app.send_with(Method::GET, &path, Some(session), None, &[("sec-fetch-dest", "iframe")])
                .await
        }
    };
    let served = in_frame(frame_key, 1).await?;
    let in_tab = app
        .send_with(
            Method::GET,
            &block_path(1, frame_key),
            Some(&session),
            None,
            &[("sec-fetch-dest", "document")],
        )
        .await?;
    let no_dest = get(&app, &session, &block_path(1, frame_key)).await?;
    let code = in_frame(code_key, 1).await?;
    let unknown_key = in_frame("000000000000", 1).await?;
    let unknown_version = in_frame(frame_key, 2).await?;

    // Assert
    expect_that!(blocks[1]["kind"], eq(&json!("frame")));
    expect_that!(served.status, eq(StatusCode::OK));
    let header = |name: &str| {
        served
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    expect_that!(header("content-type"), some(eq("text/html; charset=utf-8")));
    expect_that!(header("x-content-type-options"), some(eq("nosniff")));
    expect_that!(
        header("content-security-policy"),
        some(eq(
            "sandbox allow-scripts; default-src 'none'; script-src 'sha256-n0jVdI9k5L2FxTKhheW+jE/pgs01mU0GBstt3K3WTPk='; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'"
        ))
    );
    expect_that!(header("cache-control"), some(eq("private, no-cache")));
    expect_that!(header("referrer-policy"), some(eq("no-referrer")));
    expect_that!(header("x-frame-options"), none());
    let body = String::from_utf8(served.raw)?;
    expect_that!(body, starts_with("<title>T</title><b>Hi</b>\n<script>"));
    expect_that!(body, contains_substring("upheapFrameHeight"));
    expect_that!(body, not(contains_substring("```")));
    expect_that!(in_tab.status, eq(StatusCode::NOT_FOUND));
    expect_that!(no_dest.status, eq(StatusCode::NOT_FOUND));
    expect_that!(code.status, eq(StatusCode::NOT_FOUND));
    expect_that!(unknown_key.status, eq(StatusCode::NOT_FOUND));
    expect_that!(unknown_version.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_html_block_left_open_at_its_end_is_closed_before_the_height_script() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let source = "```html\n<p>Notes</p><textarea>draft\n```\n";
    let published = publish(&app, &session, &path, "Mockup", source).await?;
    let frame_key = published.body["blocks"][0]["key"].as_str().context("frame key")?;

    // Act
    let served = app
        .send_with(
            Method::GET,
            &format!("{path}/1/versions/1/blocks/{frame_key}"),
            Some(&session),
            None,
            &[("sec-fetch-dest", "iframe")],
        )
        .await?;

    // Assert
    expect_that!(served.status, eq(StatusCode::OK));
    let body = String::from_utf8(served.raw)?;
    expect_that!(body, starts_with("<p>Notes</p><textarea>draft\n</textarea><script>"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_html_block_over_256_kb_is_refused_with_its_line() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let source = format!("Text.\n\n```html\n{}\n```\n", "x".repeat(262_144));

    // Act
    let refused = publish(&app, &session, &path, "Big", &source).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
    expect_that!(refused.body["code"], eq(&json!("html_too_large")));
    expect_that!(refused.body["field"], eq(&json!("source")));
    expect_that!(
        refused.body["title"].as_str(),
        some(eq("html block at line 3 is 257 KB; a block may hold at most 256 KB"))
    );
    Ok(())
}

const DIFF_V1: &str = "Intro stays.\n\nShip the web app on Friday\n\nGoes away.\n";
const DIFF_V2: &str = "Intro stays.\n\nShip the web app on Monday\n\nGoes away.\n";
const DIFF_V3: &str = "Intro stays.\n\nShip the web app on Monday\n\nBrand new.\n";

fn changes(diff: &Value) -> Vec<&str> {
    diff["blocks"]
        .as_array()
        .map(|blocks| blocks.iter().filter_map(|block| block["change"].as_str()).collect())
        .unwrap_or_default()
}

#[gtest]
#[tokio::test]
async fn a_diff_defaults_to_the_latest_version_against_the_one_before() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", DIFF_V1).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V2).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V3).await?;

    // Act
    let response = get(&app, &session, &format!("{path}/1/diff")).await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::OK));
    expect_that!(response.body["from"]["number"], eq(&json!(2)));
    expect_that!(response.body["to"]["number"], eq(&json!(3)));
    expect_that!(
        changes(&response.body),
        elements_are![eq(&"same"), eq(&"same"), eq(&"changed")]
    );
    let changed = &response.body["blocks"][2];
    expect_that!(changed["text"], eq(&json!("Brand new.\n")));
    expect_that!(changed["old"]["text"], eq(&json!("Goes away.\n")));
    expect_that!(changed["words"], eq(&Value::Null));
    expect_that!(response.body["blocks"][0]["old"], eq(&Value::Null));
    expect_that!(response.body["blocks"][0]["words"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_diff_of_an_explicit_pair_has_a_word_diff_in_a_changed_paragraph() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", DIFF_V1).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V2).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V3).await?;

    // Act
    let response = get(&app, &session, &format!("{path}/1/diff?from=1&to=3")).await?;

    // Assert
    expect_that!(response.status, eq(StatusCode::OK));
    expect_that!(response.body["from"]["number"], eq(&json!(1)));
    expect_that!(response.body["to"]["number"], eq(&json!(3)));
    expect_that!(
        changes(&response.body),
        elements_are![eq(&"same"), eq(&"changed"), eq(&"changed")]
    );
    let paragraph = &response.body["blocks"][1];
    expect_that!(paragraph["old"]["text"], eq(&json!("Ship the web app on Friday\n")));
    expect_that!(paragraph["words"]["pieces"].as_array().map(Vec::len), some(gt(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_diff_of_an_unknown_document_or_version_is_not_found() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", DIFF_V1).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V2).await?;

    // Act
    let no_document = get(&app, &session, &format!("{path}/9/diff")).await?;
    let no_to = get(&app, &session, &format!("{path}/1/diff?to=9")).await?;

    // Assert
    expect_that!(no_document.status, eq(StatusCode::NOT_FOUND));
    expect_that!(no_to.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_diff_whose_from_is_not_older_than_to_is_refused_on_from() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Plan", DIFF_V1).await?;

    // Act
    let no_params = get(&app, &session, &format!("{path}/1/diff")).await?;
    publish(&app, &session, &format!("{path}/1/versions"), "Plan", DIFF_V2).await?;
    let equal = get(&app, &session, &format!("{path}/1/diff?from=2&to=2")).await?;
    let reversed = get(&app, &session, &format!("{path}/1/diff?from=2&to=1")).await?;

    // Assert
    for response in [no_params, equal, reversed] {
        expect_that!(response.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
        expect_that!(response.body["code"], eq(&json!("invalid_fields")));
        expect_that!(response.body["field"], eq(&json!("from")));
    }
    Ok(())
}

/// A PNG header with `n` after it, so each `n` is a different image of 9 bytes.
fn png_with(n: u8) -> Vec<u8> {
    let mut bytes = PNG[..8].to_vec();
    bytes.push(n);
    bytes
}

#[gtest]
#[tokio::test]
async fn an_item_takes_no_new_image_past_its_count_but_takes_one_it_has() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let app = app.with_settings(Settings {
        documents: DocumentLimits {
            item_max_images: 2,
            ..DocumentLimits::default()
        },
        ..Settings::default()
    });

    // Act
    let first = upload(&app, &session, &heap, &key, &png_with(1)).await?;
    let second = upload(&app, &session, &heap, &key, &png_with(2)).await?;
    let third = upload(&app, &session, &heap, &key, &png_with(3)).await?;
    let again = upload(&app, &session, &heap, &key, &png_with(1)).await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::CREATED));
    expect_that!(second.status, eq(StatusCode::CREATED));
    expect_that!(third.status, eq(StatusCode::CONFLICT));
    expect_that!(third.body["code"], eq(&json!("too_many_item_images")));
    expect_that!(again.status, eq(StatusCode::CREATED));
    expect_that!(again.body, eq(&first.body));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_takes_no_new_image_past_its_bytes_but_takes_one_it_has() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let app = app.with_settings(Settings {
        documents: DocumentLimits {
            item_images_max_bytes: png_with(1).len() as u64 + 5,
            ..DocumentLimits::default()
        },
        ..Settings::default()
    });

    // Act
    let first = upload(&app, &session, &heap, &key, &png_with(1)).await?;
    let second = upload(&app, &session, &heap, &key, &png_with(2)).await?;
    let again = upload(&app, &session, &heap, &key, &png_with(1)).await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::CREATED));
    expect_that!(second.status, eq(StatusCode::CONFLICT));
    expect_that!(second.body["code"], eq(&json!("item_images_too_large")));
    expect_that!(again.status, eq(StatusCode::CREATED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_has_at_most_fifty_documents() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    for n in 0..50 {
        let published = publish(&app, &session, &path, "Doc", &format!("Text {n}.\n")).await?;
        expect_that!(published.status, eq(StatusCode::CREATED));
    }

    // Act
    let one_more = publish(&app, &session, &path, "Doc", "One more.\n").await?;
    let new_version = publish(&app, &session, &format!("{path}/1/versions"), "Doc", "Edited.\n").await?;

    // Assert
    expect_that!(one_more.status, eq(StatusCode::CONFLICT));
    expect_that!(one_more.body["code"], eq(&json!("too_many_documents")));
    expect_that!(new_version.status, eq(StatusCode::CREATED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_document_has_at_most_five_hundred_versions() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    publish(&app, &session, &path, "Doc", "Version 1.\n").await?;
    let versions = format!("{path}/1/versions");
    for n in 2..=500 {
        let published = publish(&app, &session, &versions, "Doc", &format!("Version {n}.\n")).await?;
        expect_that!(published.status, eq(StatusCode::CREATED));
    }

    // Act
    let one_more = publish(&app, &session, &versions, "Doc", "Version 501.\n").await?;

    // Assert
    expect_that!(one_more.status, eq(StatusCode::CONFLICT));
    expect_that!(one_more.body["code"], eq(&json!("too_many_versions")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_version_naming_an_image_the_item_lacks_is_refused_and_nothing_is_written() -> Result<()> {
    // Arrange
    let (app, session, heap, key) = note().await?;
    let path = documents_path(&app, &heap, &key).await?;
    let uploaded = upload(&app, &session, &heap, &key, PNG).await?;
    let have = uploaded.body["address"].as_str().context("no address")?.to_owned();
    let lacked = format!("image:{}", "a".repeat(64));
    let source = format!(
        "![a]({have})\n\n![b]({lacked})\n\n![c](image:nope)\n\n`![d](image:{})`\n",
        "b".repeat(64)
    );
    let first = publish(&app, &session, &path, "Plan", &format!("![a]({have})\n")).await?;
    let versions = format!("{path}/1/versions");

    // Act
    let new_document = publish(&app, &session, &path, "Plan", &source).await?;
    let new_version = publish(&app, &session, &versions, "Plan", &source).await?;
    let listed = get(&app, &session, &path).await?;

    // Assert
    expect_that!(first.status, eq(StatusCode::CREATED));
    for refused in [&new_document, &new_version] {
        expect_that!(refused.status, eq(StatusCode::UNPROCESSABLE_ENTITY));
        expect_that!(refused.body["code"], eq(&json!("missing_image")));
        expect_that!(refused.body["field"], eq(&json!("source")));
        expect_that!(
            refused.body["title"],
            eq(&json!(format!(
                "the item has no image {lacked}\nthe item has no image image:nope"
            )))
        );
    }
    expect_that!(listed.body["documents"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(
        listed.body["documents"][0]["versions"].as_array().map(Vec::len),
        some(eq(1))
    );
    Ok(())
}
