//! The issue calls against an axum fake that records what it was sent.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::IntoResponse;
use googletest::prelude::*;
use jira::{Client, IssueEdit, JiraError, NewIssue};
use serde_json::{Value, json};

/// What a request carried: method, address and JSON body.
type Request = (Method, String, Option<Value>);

#[derive(Clone)]
struct Fake {
    status: u16,
    answer: &'static str,
    requests: Arc<Mutex<Vec<Request>>>,
}

async fn record(State(fake): State<Fake>, method: Method, uri: Uri, body: Bytes) -> impl IntoResponse {
    fake.requests.lock().unwrap_or_else(PoisonError::into_inner).push((
        method,
        uri.to_string(),
        serde_json::from_slice(&body).ok(),
    ));
    (
        StatusCode::from_u16(fake.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        fake.answer,
    )
}

async fn client_for(status: u16, answer: &'static str) -> Result<(Client, Fake)> {
    let fake = Fake {
        status,
        answer,
        requests: Arc::default(),
    };
    let app = Router::new().fallback(record).with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let site = url::Url::parse(&format!("http://{}", listener.local_addr()?))?;
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = Client::new(site, "me@example.com".to_owned(), "secret-token".to_owned())?;
    Ok((client, fake))
}

fn only_request(fake: &Fake) -> Result<Request> {
    let requests = fake.requests.lock().unwrap_or_else(PoisonError::into_inner);
    requests.first().cloned().context("no request was made")
}

#[gtest]
#[tokio::test]
async fn loads_an_issue_with_the_fields_asked_for() -> Result<()> {
    let answer = r#"{"id":"10","key":"PROJ-1","fields":{"summary":"Epic","issuetype":{"name":"Epic","hierarchyLevel":1},
        "project":{"id":"1"},"status":{"name":"To Do","statusCategory":{"key":"new"}},"parent":{"id":"9"}}}"#;
    let (client, fake) = client_for(200, answer).await?;

    let issue = client.load_issue("PROJ-1", "issuetype,project").await?;

    expect_that!(issue.key, eq("PROJ-1"));
    expect_that!(issue.fields.issue_type.map(|t| t.hierarchy_level), some(eq(1)));
    expect_that!(issue.fields.status.map(|s| s.category.key), some(eq("new")));
    expect_that!(issue.fields.parent.map(|p| p.id), some(eq("9")));
    let (method, uri, body) = only_request(&fake)?;
    expect_that!(method, eq(Method::GET));
    expect_that!(uri, eq("/rest/api/3/issue/PROJ-1?fields=issuetype%2Cproject"));
    expect_that!(body, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_404_is_not_found() -> Result<()> {
    let (client, _) = client_for(404, r#"{"errorMessages":["Issue does not exist"]}"#).await?;

    let error = client
        .load_issue("PROJ-9", "summary")
        .await
        .err()
        .context("expected an error")?;

    expect_that!(error, matches_pattern!(JiraError::NotFound));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn creates_an_issue_under_the_epic() -> Result<()> {
    let (client, fake) = client_for(201, r#"{"id":"11","key":"PROJ-2"}"#).await?;
    let description = json!({ "type": "doc", "version": 1, "content": [] });

    let created = client
        .create_issue(&NewIssue {
            project_id: "1",
            issue_type: "Task",
            parent_id: "10",
            summary: "Rotate",
            description: Some(description.clone()),
        })
        .await?;

    expect_that!(created.key, eq("PROJ-2"));
    let (method, uri, body) = only_request(&fake)?;
    expect_that!(method, eq(Method::POST));
    expect_that!(uri, eq("/rest/api/3/issue"));
    expect_that!(
        body,
        some(eq(&json!({ "fields": {
            "project": { "id": "1" },
            "issuetype": { "name": "Task" },
            "parent": { "id": "10" },
            "summary": "Rotate",
            "description": description,
        } })))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn edits_only_the_fields_given() -> Result<()> {
    let (client, fake) = client_for(204, "").await?;

    client
        .edit_issue(
            "11",
            &IssueEdit {
                summary: Some("New"),
                description: Some(Value::Null),
                parent_id: None,
            },
        )
        .await?;

    let (method, uri, body) = only_request(&fake)?;
    expect_that!(method, eq(Method::PUT));
    expect_that!(uri, eq("/rest/api/3/issue/11"));
    expect_that!(
        body,
        some(eq(&json!({ "fields": { "summary": "New", "description": null } })))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn lists_transitions_with_their_fields_and_makes_one() -> Result<()> {
    let answer = r#"{"transitions":[{"id":"31","name":"Done","to":{"name":"Done","statusCategory":{"key":"done"}},
        "fields":{"resolution":{"allowedValues":[{"id":"1","name":"Done"},{"id":"2","name":"Won't Do"}]}}}]}"#;
    let (client, fake) = client_for(200, answer).await?;

    let transitions = client.list_transitions("11").await?;
    client.transition_issue("11", "31", Some("2")).await?;

    expect_that!(transitions.len(), eq(1));
    expect_that!(transitions[0].to.category.key, eq("done"));
    expect_that!(
        transitions[0].fields["resolution"].allowed_values[1].name,
        eq("Won't Do")
    );
    let requests = fake.requests.lock().unwrap_or_else(PoisonError::into_inner).clone();
    expect_that!(
        requests[0].1,
        eq("/rest/api/3/issue/11/transitions?expand=transitions.fields")
    );
    expect_that!(requests[1].0, eq(&Method::POST));
    expect_that!(
        requests[1].2,
        some(eq(
            &json!({ "transition": { "id": "31" }, "fields": { "resolution": { "id": "2" } } })
        ))
    );
    Ok(())
}
