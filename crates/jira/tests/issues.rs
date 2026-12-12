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
            priority: Some("Highest"),
            due_date: Some("2027-03-12".to_owned()),
            labels: Some(vec!["a".to_owned(), "b-c".to_owned()]),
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
            "priority": { "name": "Highest" },
            "duedate": "2027-03-12",
            "labels": ["a", "b-c"],
        } })))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn edits_only_the_fields_given() -> Result<()> {
    let (client, fake) = client_for(204, "").await?;

    let answer = client
        .edit_issue(
            "11",
            &IssueEdit {
                summary: Some("New"),
                ..IssueEdit::default()
            },
        )
        .await?;

    let (method, uri, body) = only_request(&fake)?;
    expect_that!(answer, none());
    expect_that!(method, eq(Method::PUT));
    expect_that!(uri, eq("/rest/api/3/issue/11"));
    expect_that!(body, some(eq(&json!({ "fields": { "summary": "New" } }))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_edit_of_the_description_returns_the_issue_as_jira_stored_it() -> Result<()> {
    let adf = json!({ "type": "doc", "version": 1, "content": [] });
    let answer = r#"{"id":"11","key":"PROJ-11","fields":{"description":{"type":"doc","version":1,"content":[{"type":"paragraph"}]}}}"#;
    let (client, fake) = client_for(200, answer).await?;

    let issue = client
        .edit_issue(
            "11",
            &IssueEdit {
                description: Some(adf.clone()),
                ..IssueEdit::default()
            },
        )
        .await?;

    let (_, uri, body) = only_request(&fake)?;
    expect_that!(uri, eq("/rest/api/3/issue/11?returnIssue=true"));
    expect_that!(body, some(eq(&json!({ "fields": { "description": adf } }))));
    let issue = issue.context("expected the issue")?;
    expect_that!(
        issue.fields.description,
        some(eq(
            &json!({ "type": "doc", "version": 1, "content": [{ "type": "paragraph" }] })
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn edits_priority_due_date_and_labels_and_clears_the_due_date() -> Result<()> {
    let (client, fake) = client_for(204, "").await?;

    client
        .edit_issue(
            "11",
            &IssueEdit {
                priority: Some("High"),
                due_date: Some(None),
                labels: Some(vec![]),
                ..IssueEdit::default()
            },
        )
        .await?;

    let (_, _, body) = only_request(&fake)?;
    expect_that!(
        body,
        some(eq(&json!({ "fields": {
            "priority": { "name": "High" },
            "duedate": null,
            "labels": [],
        } })))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_400_exposes_the_fields_it_names() -> Result<()> {
    let body =
        r#"{"errorMessages":[],"errors":{"priority":"Field 'priority' cannot be set.","labels":"No such field."}}"#;
    let (client, _) = client_for(400, body).await?;

    let error = client
        .edit_issue("11", &IssueEdit::default())
        .await
        .err()
        .context("expected an error")?;

    expect_that!(
        error.field_errors().keys().collect::<Vec<_>>(),
        elements_are![eq(&"labels"), eq(&"priority")]
    );
    expect_that!(
        error.to_string(),
        contains_substring("priority: Field 'priority' cannot be set.")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_load_reads_priority_due_date_and_labels() -> Result<()> {
    let answer =
        r#"{"id":"1","key":"PROJ-1","fields":{"priority":{"name":"High"},"duedate":"2027-03-12","labels":["x"]}}"#;
    let (client, _) = client_for(200, answer).await?;

    let issue = client.load_issue("PROJ-1", "priority,duedate,labels").await?;

    expect_that!(issue.fields.priority.map(|p| p.name), some(eq("High")));
    expect_that!(issue.fields.duedate, some(eq("2027-03-12")));
    expect_that!(issue.fields.labels, some(elements_are![eq("x")]));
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

#[gtest]
#[tokio::test]
async fn lists_an_issues_comments_with_author_and_body() -> Result<()> {
    let answer = r#"{"comments":[
        {"id":"7","author":{"displayName":"Grace"},"body":{"type":"doc","version":1,"content":[]}},
        {"id":"8","body":null},
        {"id":"9","author":{"accountId":"x"},"body":null}]}"#;
    let (client, fake) = client_for(200, answer).await?;

    let comments = client.list_comments("11").await?;

    expect_that!(comments.len(), eq(3));
    expect_that!(comments[0].id, eq("7"));
    expect_that!(
        comments[2].author.as_ref().map(|a| a.display_name.is_none()),
        some(eq(true))
    );
    expect_that!(
        comments[0].author.as_ref().and_then(|a| a.display_name.as_deref()),
        some(eq("Grace"))
    );
    expect_that!(comments[0].body, some(anything()));
    expect_that!(comments[1].author, none());
    expect_that!(comments[1].body, none());
    let (method, uri, body) = only_request(&fake)?;
    expect_that!(method, eq(Method::GET));
    expect_that!(uri, eq("/rest/api/3/issue/11/comment?orderBy=created&maxResults=5000"));
    expect_that!(body, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn adds_a_comment_with_an_adf_body() -> Result<()> {
    let (client, fake) = client_for(201, r#"{"id":"9"}"#).await?;
    let adf = json!({ "type": "doc", "version": 1, "content": [] });

    let created = client.add_comment("11", adf.clone()).await?;

    expect_that!(created.id, eq("9"));
    let (method, uri, body) = only_request(&fake)?;
    expect_that!(method, eq(Method::POST));
    expect_that!(uri, eq("/rest/api/3/issue/11/comment"));
    expect_that!(body, some(eq(&json!({ "body": adf }))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn searches_with_jql_and_follows_the_page_token() -> Result<()> {
    let answer = r#"{"issues":[{"id":"1","fields":{"updated":"2026-12-11T10:00:00.000+0000"}},{"id":"2"}],"nextPageToken":"abc"}"#;
    let (client, fake) = client_for(200, answer).await?;

    let first = client.search_issues("parent = 5", None).await?;
    client.search_issues("parent = 5", Some("abc")).await?;

    expect_that!(first.issues.len(), eq(2));
    expect_that!(first.issues[0].updated(), some(eq("2026-12-11T10:00:00.000+0000")));
    expect_that!(first.issues[1].updated(), none());
    expect_that!(first.next_page_token, some(eq("abc")));
    let requests = fake.requests.lock().unwrap_or_else(PoisonError::into_inner).clone();
    expect_that!(requests[0].0, eq(&Method::POST));
    expect_that!(requests[0].1, eq("/rest/api/3/search/jql"));
    expect_that!(
        requests[0].2,
        some(eq(
            &json!({ "jql": "parent = 5", "fields": ["updated", "description"], "maxResults": 5000 })
        ))
    );
    expect_that!(
        requests[1].2,
        some(eq(
            &json!({ "jql": "parent = 5", "fields": ["updated", "description"], "maxResults": 5000, "nextPageToken": "abc" })
        ))
    );
    Ok(())
}
