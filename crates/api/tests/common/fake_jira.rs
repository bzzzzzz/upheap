//! A fake Jira Cloud site: an axum server on a free local port that answers `GET /rest/api/3/myself`, counts the
//! requests, and answers with the status the test sets, after the delay the test sets.

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::Result;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use serde_json::json;
use service::jira::JiraSettings;
use tokio::net::TcpListener;

pub const ACCOUNT_ID: &str = "557058:abc";
pub const DISPLAY_NAME: &str = "Eugene Jay";

#[derive(Default)]
struct Shared {
    requests: AtomicUsize,
    /// `0` answers `200`.
    status: AtomicU16,
    delay_ms: AtomicU64,
}

pub struct FakeJira {
    /// `http://127.0.0.1:<port>/`, as `url::Url` writes it: the key of the site's rows.
    pub site: String,
    shared: Arc<Shared>,
}

async fn myself(State(shared): State<Arc<Shared>>) -> impl IntoResponse {
    shared.requests.fetch_add(1, Ordering::SeqCst);
    let delay = shared.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
    match shared.status.load(Ordering::SeqCst) {
        0 | 200 => (
            StatusCode::OK,
            axum::Json(json!({ "accountId": ACCOUNT_ID, "displayName": DISPLAY_NAME, "active": true })),
        )
            .into_response(),
        status => StatusCode::from_u16(status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            .into_response(),
    }
}

impl FakeJira {
    pub async fn start() -> Result<Self> {
        let shared = Arc::new(Shared::default());
        let app = Router::new()
            .route("/rest/api/3/myself", get(myself))
            .with_state(shared.clone());
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let site = format!("http://{}/", listener.local_addr()?);
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(Self { site, shared })
    }

    /// The settings of a server that talks to this site.
    pub fn settings(&self) -> Result<JiraSettings> {
        let client = jira::Client::new(
            url::Url::parse(&self.site)?,
            "bot@example.test".to_owned(),
            "fake-api-token".to_owned(),
        )?;
        Ok(JiraSettings::new(Arc::new(client), self.site.clone()))
    }

    /// How many requests the site has answered or is answering.
    pub fn requests(&self) -> usize {
        self.shared.requests.load(Ordering::SeqCst)
    }

    /// Answers with `status` from now on.
    pub fn answer_with(&self, status: u16) {
        self.shared.status.store(status, Ordering::SeqCst);
    }

    /// Takes `delay` to answer from now on.
    pub fn answer_after(&self, delay: Duration) {
        self.shared
            .delay_ms
            .store(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX), Ordering::SeqCst);
    }
}
