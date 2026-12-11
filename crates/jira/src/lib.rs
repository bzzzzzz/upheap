//! A small Jira Cloud REST client: basic auth with an account's email and API token, and the one call the server
//! makes so far. Depends on nothing in the workspace.
//!
//! Every call goes through one private helper that maps Jira's refusals to [`JiraError`] and waits out a short
//! rate limit. Nothing here logs: the caller decides what an error means, and the token is in no error.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

/// How long one request may take, connecting and reading the body.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest `Retry-After` the client waits out; a longer one is the caller's to handle.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);
/// How many times a rate-limited request is sent again.
const MAX_RETRIES: u32 = 2;

/// Why a call to Jira failed.
#[derive(Debug, thiserror::Error)]
pub enum JiraError {
    #[error("Jira refused the account's credentials (status {status})")]
    Unauthorized { status: u16 },
    #[error("Jira is rate limiting the account{}", retry_hint(*.retry_after))]
    RateLimited { retry_after: Option<Duration> },
    #[error("Jira answered with status {status}{}", message_list(.messages))]
    Status { status: u16, messages: Vec<String> },
    #[error("can't reach Jira")]
    Transport(#[source] reqwest::Error),
    #[error("Jira's answer can't be read")]
    Body(#[source] reqwest::Error),
}

fn retry_hint(retry_after: Option<Duration>) -> String {
    retry_after.map_or_else(String::new, |wait| format!(", asking to wait {} s", wait.as_secs()))
}

fn message_list(messages: &[String]) -> String {
    if messages.is_empty() {
        String::new()
    } else {
        format!(": {}", messages.join("; "))
    }
}

/// Why the HTTP client can't be built.
#[derive(Debug, thiserror::Error)]
#[error("can't build the HTTP client for Jira")]
pub struct ClientError(#[source] reqwest::Error);

/// The account the credentials belong to.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Myself {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
}

/// Jira's error body: `errorMessages` and a map from field to message.
#[derive(Default, Deserialize)]
struct ErrorBody {
    #[serde(default, rename = "errorMessages")]
    error_messages: Vec<String>,
    #[serde(default)]
    errors: BTreeMap<String, String>,
}

/// A Jira Cloud site and the account that calls it. Has no `Debug`: it holds the API token.
pub struct Client {
    http: reqwest::Client,
    site: url::Url,
    email: String,
    api_token: String,
}

impl Client {
    /// A client for `site` that signs in as `email` with `api_token`. No redirects, so the token never goes to
    /// another address, and a 10 s timeout. Makes no request.
    pub fn new(site: url::Url, email: String, api_token: String) -> Result<Self, ClientError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .map_err(ClientError)?;
        Ok(Self {
            http,
            site,
            email,
            api_token,
        })
    }

    /// The account the credentials belong to: `GET /rest/api/3/myself`.
    pub async fn load_myself(&self) -> Result<Myself, JiraError> {
        let response = self.send("rest/api/3/myself").await?;
        response.json().await.map_err(JiraError::Body)
    }

    /// GETs `path` under the site and returns the answer when it is a success. Waits out a `429` whose `Retry-After`
    /// is short, at most twice.
    async fn send(&self, path: &str) -> Result<reqwest::Response, JiraError> {
        // The site has no path, query or fragment (configuration refuses them), so its serialisation ends in `/`
        // and the path goes straight after it.
        let url = format!("{}{path}", self.site);
        let mut retries = 0;
        loop {
            let response = self
                .http
                .get(&url)
                .basic_auth(&self.email, Some(&self.api_token))
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .map_err(JiraError::Transport)?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            match status.as_u16() {
                code @ (401 | 403) => return Err(JiraError::Unauthorized { status: code }),
                429 => {
                    let retry_after = response
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|value| value.trim().parse::<u64>().ok())
                        .map(Duration::from_secs);
                    match retry_after {
                        Some(wait) if wait <= MAX_RETRY_WAIT && retries < MAX_RETRIES => {
                            retries += 1;
                            tokio::time::sleep(wait).await;
                        }
                        _ => return Err(JiraError::RateLimited { retry_after }),
                    }
                }
                code => {
                    let body: ErrorBody = response.json().await.unwrap_or_default();
                    let messages = body
                        .error_messages
                        .into_iter()
                        .chain(
                            body.errors
                                .into_iter()
                                .map(|(field, message)| format!("{field}: {message}")),
                        )
                        .collect();
                    return Err(JiraError::Status { status: code, messages });
                }
            }
        }
    }
}
