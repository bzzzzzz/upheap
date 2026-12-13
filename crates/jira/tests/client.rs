//! The client against an axum fake on a free local port.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine;
use googletest::prelude::*;
use jira::{Client, JiraError};

#[derive(Clone, Default)]
struct Fake {
    /// The answers in order; the last one repeats.
    answers: Arc<Vec<(u16, Option<&'static str>, String)>>,
    calls: Arc<AtomicUsize>,
    authorization: Arc<Mutex<Option<String>>>,
}

async fn myself(State(fake): State<Fake>, headers: HeaderMap) -> Response {
    let n = fake.calls.fetch_add(1, Ordering::SeqCst);
    *fake.authorization.lock().unwrap_or_else(PoisonError::into_inner) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let (status, retry_after, body) = &fake.answers[n.min(fake.answers.len() - 1)];
    let mut response = (
        StatusCode::from_u16(*status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        body.clone(),
    )
        .into_response();
    if let Some(wait) = retry_after {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static(wait));
    }
    response
}

async fn client_for(answers: Vec<(u16, Option<&'static str>, String)>) -> Result<(Client, Fake)> {
    let fake = Fake {
        answers: Arc::new(answers),
        ..Fake::default()
    };
    let app = Router::new()
        .route("/rest/api/3/myself", get(myself))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let site = url::Url::parse(&format!("http://{}", listener.local_addr()?))?;
    tokio::spawn(async move { axum::serve(listener, app).await });
    let client = Client::new(site, "me@example.com".to_owned(), "secret-token".to_owned())?;
    Ok((client, fake))
}

const ME: &str = r#"{"accountId":"557058:abc","displayName":"Eugene Jay","active":true}"#;

#[gtest]
#[tokio::test]
async fn reads_the_account_with_basic_auth() -> Result<()> {
    let (client, fake) = client_for(vec![(200, None, ME.to_owned())]).await?;
    let me = client.load_myself().await?;
    expect_that!(me.account_id, eq("557058:abc"));
    expect_that!(me.display_name, eq("Eugene Jay"));
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("me@example.com:secret-token")
    );
    let sent = fake
        .authorization
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    expect_that!(sent.as_deref(), some(eq(expected.as_str())));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn refused_credentials_are_unauthorized() -> Result<()> {
    let (client, _) = client_for(vec![(401, None, String::new())]).await?;
    let error = client.load_myself().await.err().context("expected an error")?;
    expect_that!(error, matches_pattern!(JiraError::Unauthorized { status: eq(&401) }));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_403_is_forbidden_not_unauthorized() -> Result<()> {
    let (client, _) = client_for(vec![(403, None, String::new())]).await?;
    let error = client.load_myself().await.err().context("expected an error")?;
    expect_that!(error, matches_pattern!(JiraError::Forbidden { status: eq(&403) }));
    expect_that!(error.is_transient(), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn only_server_errors_and_rate_limits_are_transient() -> Result<()> {
    let (client, _) = client_for(vec![
        (503, None, String::new()),
        (400, None, String::new()),
        (429, Some("60"), String::new()),
        (408, None, String::new()),
    ])
    .await?;
    let unavailable = client.load_myself().await.err().context("expected an error")?;
    let refused = client.load_myself().await.err().context("expected an error")?;
    let limited = client.load_myself().await.err().context("expected an error")?;
    let timed_out = client.load_myself().await.err().context("expected an error")?;
    expect_that!(unavailable.is_transient(), eq(true));
    expect_that!(unavailable.is_server_error(), eq(true));
    expect_that!(timed_out.is_transient(), eq(true));
    expect_that!(timed_out.is_server_error(), eq(false));
    expect_that!(refused.is_transient(), eq(false));
    expect_that!(limited.is_transient(), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn waits_out_a_short_rate_limit() -> Result<()> {
    let (client, fake) = client_for(vec![(429, Some("1"), String::new()), (200, None, ME.to_owned())]).await?;
    expect_that!(client.load_myself().await, ok(anything()));
    expect_that!(fake.calls.load(Ordering::SeqCst), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn returns_a_long_rate_limit() -> Result<()> {
    let (client, fake) = client_for(vec![(429, Some("60"), String::new())]).await?;
    let error = client.load_myself().await.err().context("expected an error")?;
    expect_that!(
        error,
        matches_pattern!(JiraError::RateLimited {
            retry_after: some(eq(&std::time::Duration::from_secs(60)))
        })
    );
    expect_that!(fake.calls.load(Ordering::SeqCst), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_error_names_the_jira_field() -> Result<()> {
    let body = r#"{"errorMessages":["Bad request"],"errors":{"priority":"Priority is required"}}"#;
    let (client, _) = client_for(vec![(400, None, body.to_owned())]).await?;
    let error = client.load_myself().await.err().context("expected an error")?;
    expect_that!(error, matches_pattern!(JiraError::Status { status: eq(&400), .. }));
    let text = error.to_string();
    expect_that!(text, contains_substring("priority: Priority is required"));
    expect_that!(text, contains_substring("Bad request"));
    expect_that!(text, not(contains_substring("secret-token")));
    Ok(())
}
