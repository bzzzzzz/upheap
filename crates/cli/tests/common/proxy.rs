//! A server behind a fake sign-on proxy, and the browser of a person who signs in at the fake identity provider.
//!
//! Used by `proxy_sign_in.rs`, which also pulls in the API tests' fake provider as `oidc`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result};
use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use cli::Browser;
use domain::Timestamp;
use serde_json::json;
use service::SystemRandom;
use service::proxy_auth::ProxyAuth;

use crate::common::TestServer;
use crate::oidc::{Claims, FakeProvider, parse_public_authorization};

/// The audience of the ID tokens the proxy forwards for browsers.
pub const PROXY_AUDIENCE: &str = "upheap-proxy";
/// The CLI's client at the fake provider, which the server publishes.
pub const CLI_CLIENT_ID: &str = "upheap-cli";
const PROXY_HEADER: &str = "x-authn-id-token";
const CLI_ID_HEADER: &str = "x-cli-id-token";
const CLI_ACCESS_HEADER: &str = "x-cli-access-token";

/// What the fake proxy refuses, besides requests without the CLI's tokens.
#[derive(Default)]
pub struct ProxySwitches {
    block_discovery: AtomicBool,
    refuse_all: AtomicBool,
}

impl ProxySwitches {
    /// Also asks for the tokens on `GET /api/v1/auth/oidc`, which a proxy that blocks it does.
    pub fn block_discovery(&self) {
        self.block_discovery.store(true, Ordering::SeqCst);
    }

    /// Refuses every request, as a proxy does that no longer accepts the session.
    pub fn refuse_all(&self) {
        self.refuse_all.store(true, Ordering::SeqCst);
    }
}

/// The real router in proxy mode with the CLI's sign-in on, behind a proxy that answers `302` to its login page unless
/// a request carries the CLI's two token headers (or the proxy's own header, as a browser's request does), and lets
/// `GET /api/v1/auth/oidc` through. The server's clock is the real one, as the fake provider signs with it.
pub async fn start_behind_proxy(provider: &FakeProvider) -> Result<(TestServer, Arc<ProxySwitches>)> {
    let proxy = ProxyAuth::new(PROXY_HEADER, &provider.issuer, PROXY_AUDIENCE)?.with_cli(
        CLI_CLIENT_ID,
        CLI_ID_HEADER,
        Some(CLI_ACCESS_HEADER),
        "openid email profile offline_access",
    )?;
    let switches = Arc::new(ProxySwitches::default());
    let in_front = switches.clone();
    let now = Timestamp::from_millis(chrono::Utc::now().timestamp_millis()).context("now in range")?;
    let server = TestServer::start_configured(
        Arc::new(SystemRandom),
        now,
        |settings| {
            settings.proxy_auth = Some(proxy);
            settings.password_sign_in = false;
            settings.allow_registration = false;
        },
        |router| {
            router.layer(axum::middleware::from_fn(move |request, next| {
                sign_on(in_front.clone(), request, next)
            }))
        },
    )
    .await?;
    Ok((server, switches))
}

async fn sign_on(switches: Arc<ProxySwitches>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let filled = |name: &str| headers.get(name).is_some_and(|value| !value.is_empty());
    let has_tokens = filled(CLI_ID_HEADER) && filled(CLI_ACCESS_HEADER);
    let discovery = request.uri().path() == "/api/v1/auth/oidc";
    let allowed = if switches.refuse_all.load(Ordering::SeqCst) {
        false
    } else if discovery && !switches.block_discovery.load(Ordering::SeqCst) {
        true
    } else {
        has_tokens || filled(PROXY_HEADER)
    };
    if allowed {
        next.run(request).await
    } else {
        (StatusCode::FOUND, [(header::LOCATION, "/login")]).into_response()
    }
}

/// Makes the account of the person `claims` vouch for, at the username step, as their browser would behind the proxy.
pub async fn make_account(
    server: &TestServer,
    provider: &FakeProvider,
    mut claims: Claims,
    username: &str,
) -> Result<()> {
    claims.fault.audience = Some(PROXY_AUDIENCE.to_owned());
    let token = provider.id_token(claims)?;
    let http = reqwest::Client::builder().no_proxy().build()?;
    let pending = http
        .get(format!("{}/api/v1/auth/oidc/pending", server.url))
        .header(PROXY_HEADER, &token)
        .send()
        .await?;
    anyhow::ensure!(pending.status() == 200, "pending: {}", pending.text().await?);
    let registered = http
        .post(format!("{}/api/v1/auth/oidc/register", server.url))
        .header(PROXY_HEADER, &token)
        .header("x-csrf-protection", "1")
        .json(&json!({ "username": username }))
        .send()
        .await?;
    anyhow::ensure!(registered.status() == 201, "register: {}", registered.text().await?);
    Ok(())
}

/// The browser of a person who signs in at the fake provider as `claims`: the provider's authorization page isn't
/// served, so it reads the URL the CLI opens, has the provider make a code for it, and calls the redirect URI with it.
pub struct ProviderBrowser {
    provider: FakeProvider,
    claims: Claims,
}

impl ProviderBrowser {
    pub fn new(provider: &FakeProvider, claims: Claims) -> Self {
        Self {
            provider: provider.clone(),
            claims,
        }
    }
}

impl Browser for ProviderBrowser {
    fn open(&self, url: &str) -> std::io::Result<()> {
        let (provider, claims, url) = (self.provider.clone(), self.claims.clone(), url.to_owned());
        // The CLI is waiting on its loopback port by the time the browser comes back, as with a real browser.
        tokio::spawn(async move {
            let result = async {
                let request = parse_public_authorization(&url)?;
                let code = provider.code_for_public(&request, claims);
                let http = reqwest::Client::builder().no_proxy().build()?;
                let back = format!("{}?code={code}&state={}", request.redirect_uri, request.state);
                http.get(back).send().await?;
                anyhow::Ok(())
            }
            .await;
            if let Err(err) = result {
                tracing::error!(error = %err, "the provider's page failed");
            }
        });
        Ok(())
    }
}
