//! Signing in at the identity provider in front of a server: OpenID Connect's authorization code flow with PKCE and a
//! loopback redirect, or the device authorization grant, and refreshing and revoking its tokens. Small requests over
//! the CLI's own HTTP client: the provider's discovery document, its device authorization endpoint, its token endpoint
//! (for a code, a device code and a refresh token) and its revocation endpoint.
//!
//! The CLI doesn't check the ID token: the server does, whenever it is sent. It only reads its `exp`, to know when to
//! refresh. Nothing asks for a nonce, as nothing would check it.
//!
//! Every endpoint the discovery document names must be `https`, or `http` on this machine, since a code, a verifier or
//! a refresh token goes there. After a sign-in, they must also be on the issuer's host or one the sign-in recorded,
//! so a provider can't send a refresh token somewhere new unseen.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::pkce::Pkce;
use super::store::{ProviderTokens, SignIn, TokenStore};
use super::{AuthError, delete_tokens, load_tokens, lock_tokens, save_tokens};
use crate::client::{ApiClient, ClientError, Credential};
use crate::config::{ServerSettings, is_loopback, server_key};

/// The header the ID token goes in when neither the server nor a flag names one.
pub const DEFAULT_ID_TOKEN_HEADER: &str = "x-cli-id-token";
/// The header the access token goes in when neither the server nor a flag names one.
pub const DEFAULT_ACCESS_TOKEN_HEADER: &str = "x-cli-access-token";
/// The scopes asked for when neither the server nor a flag names any: `offline_access` is what makes the provider
/// issue a refresh token.
pub const DEFAULT_SCOPES: &str = "openid email profile offline_access";

const DISCOVERY_PATH: &str = ".well-known/openid-configuration";

/// What the provider's discovery document says, of what the CLI uses.
#[derive(Deserialize)]
struct Discovery {
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    revocation_endpoint: Option<String>,
    #[serde(default)]
    device_authorization_endpoint: Option<String>,
}

/// The provider's endpoints.
pub struct Endpoints {
    authorization: Url,
    token: Url,
    /// Where a refresh token can be revoked. Not every provider has one.
    pub revocation: Option<Url>,
    /// Where a device code is asked for. Not every provider has one.
    device: Option<Url>,
}

impl Endpoints {
    /// The endpoints the provider names.
    fn urls(&self) -> impl Iterator<Item = &Url> {
        [
            Some(&self.authorization),
            Some(&self.token),
            self.revocation.as_ref(),
            self.device.as_ref(),
        ]
        .into_iter()
        .flatten()
    }

    /// The hosts of the endpoints that aren't the issuer's host, sorted and without repeats. Only the host counts, not
    /// the port.
    pub fn other_hosts(&self, issuer: &Url) -> Vec<String> {
        let hosts: std::collections::BTreeSet<String> = self
            .urls()
            .filter(|url| url.host_str() != issuer.host_str())
            .filter_map(|url| url.host_str().map(str::to_owned))
            .collect();
        hosts.into_iter().collect()
    }

    /// Fails with [`AuthError::ProviderEndpoint`] when an endpoint is on a host other than the issuer's that isn't in
    /// `recorded`: the hosts [`Endpoints::other_hosts`] found at sign-in.
    pub fn check_hosts(&self, issuer: &Url, recorded: &[String]) -> Result<(), AuthError> {
        let unknown = self.urls().find(|url| {
            url.host_str() != issuer.host_str()
                && !url
                    .host_str()
                    .is_some_and(|host| recorded.iter().any(|recorded| recorded == host))
        });
        match unknown {
            Some(url) => Err(AuthError::ProviderEndpoint {
                url: url.to_string(),
                reason: "which is on a host the provider didn't use at sign-in; if the provider moved it, sign in \
                         again with `upheap auth login`",
            }),
            None => Ok(()),
        }
    }
}

/// The endpoints of the provider `provider` is a client of: read from its discovery document at its issuer URL. Fails
/// with [`AuthError::ProviderEndpoint`], before any request goes there, when an endpoint isn't `https` or on this
/// machine.
pub async fn discover(provider: &ApiClient) -> Result<Endpoints, AuthError> {
    let url = Url::parse(&format!("{}/{DISCOVERY_PATH}", server_key(provider.server())))
        .map_err(|_| unreadable(DISCOVERY_PATH, provider.server().as_str()))?;
    let document = provider.get_url::<Discovery>(url).await?;
    let endpoint = |text: &str| -> Result<Url, AuthError> {
        let url = Url::parse(text).map_err(|_| unreadable(DISCOVERY_PATH, &document.body))?;
        check_scheme(url)
    };
    Ok(Endpoints {
        authorization: endpoint(&document.value.authorization_endpoint)?,
        token: endpoint(&document.value.token_endpoint)?,
        revocation: document
            .value
            .revocation_endpoint
            .as_deref()
            .map(endpoint)
            .transpose()?,
        device: document
            .value
            .device_authorization_endpoint
            .as_deref()
            .map(endpoint)
            .transpose()?,
    })
}

/// `url`, when the CLI may send a code, a verifier or a token there: `https`, or `http` on this machine.
fn check_scheme(url: Url) -> Result<Url, AuthError> {
    if url.scheme() == "https" || (url.scheme() == "http" && is_loopback(&url)) {
        return Ok(url);
    }
    Err(AuthError::ProviderEndpoint {
        url: url.to_string(),
        reason: "which isn't https; the CLI won't send anything there",
    })
}

/// A success the CLI can't read, as an answer that has no endpoint in it is.
fn unreadable(path: &str, body: &str) -> ClientError {
    ClientError::Unreadable {
        status: reqwest::StatusCode::OK,
        path: path.to_owned(),
        body: body.to_owned(),
        source: None,
    }
}

/// The provider's authorization page for the sign-in: the CLI's client, `redirect_uri`, the S256 challenge of `pkce`,
/// and `state`.
pub fn authorize_url(
    endpoints: &Endpoints,
    settings: &ServerSettings,
    redirect_uri: &str,
    pkce: &Pkce,
    state: &str,
) -> Url {
    let mut url = endpoints.authorization.clone();
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &settings.provider_client_id)
        .append_pair("redirect_uri", redirect_uri)
        .append_pair("scope", &settings.scopes)
        .append_pair("state", state)
        .append_pair("code_challenge", &pkce.challenge)
        .append_pair("code_challenge_method", "S256");
    url
}

/// A request at the token endpoint, as a public client: no secret.
#[derive(Serialize)]
struct TokenForm<'a> {
    grant_type: &'a str,
    client_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    redirect_uri: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    code_verifier: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<&'a str>,
}

/// What the token endpoint answers, of what the CLI uses.
#[derive(Deserialize)]
struct TokenAnswer {
    id_token: Option<String>,
    access_token: String,
    refresh_token: Option<String>,
    /// Seconds the access token lasts. Providers send a number, or a string of digits; anything else is left out.
    #[serde(default, deserialize_with = "lenient_seconds")]
    expires_in: Option<i64>,
}

fn lenient_seconds<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_f64().map(|seconds| seconds as i64)),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

/// A failure at the token endpoint. An answer that can't be read is [`AuthError::ProviderUnreadable`], which has no body
/// to show: the body holds tokens.
fn token_error(err: ClientError) -> AuthError {
    match err {
        ClientError::Unreadable { status, .. } if status.is_success() => AuthError::ProviderUnreadable,
        err => err.into(),
    }
}

impl TokenAnswer {
    /// The tokens, issued at `now`. A refresh may leave out the refresh token, and the one it was made with then stays
    /// good: `previous_refresh_token`. Fails with what is missing.
    fn into_tokens(self, now: i64, previous_refresh_token: Option<String>) -> Result<ProviderTokens, &'static str> {
        let id_token = self.id_token.ok_or("an ID token")?;
        let refresh_token = self.refresh_token.or(previous_refresh_token).ok_or("a refresh token")?;
        Ok(ProviderTokens {
            expires_at: expires_at(&id_token, self.expires_in, now),
            id_token,
            access_token: self.access_token,
            refresh_token,
        })
    }
}

/// Trades the code the redirect URI received for tokens. Fails with [`AuthError::ProviderIncomplete`] when the answer
/// has no ID token or no refresh token.
pub async fn exchange_code(
    provider: &ApiClient,
    endpoints: &Endpoints,
    settings: &ServerSettings,
    code: &str,
    redirect_uri: &str,
    verifier: &str,
    now: i64,
) -> Result<ProviderTokens, AuthError> {
    let form = TokenForm {
        grant_type: "authorization_code",
        client_id: &settings.provider_client_id,
        code: Some(code),
        redirect_uri: Some(redirect_uri),
        code_verifier: Some(verifier),
        refresh_token: None,
    };
    let answer = provider
        .post_form_url::<TokenAnswer>(endpoints.token.clone(), &form)
        .await
        .map_err(token_error)?;
    answer
        .value
        .into_tokens(now, None)
        .map_err(|what| AuthError::ProviderIncomplete { what })
}

/// What the device authorization endpoint answers, of what the CLI uses.
#[derive(Deserialize)]
struct DeviceAnswer {
    device_code: String,
    user_code: String,
    verification_uri: String,
    /// Seconds to wait between polls. Providers send a number, or a string of digits.
    #[serde(default, deserialize_with = "lenient_seconds")]
    interval: Option<i64>,
}

/// A device code the person is to approve at `verification_uri`.
pub struct DeviceStart {
    device_code: String,
    /// What the person enters at `verification_uri`.
    pub user_code: String,
    pub verification_uri: String,
    /// Seconds to wait before each poll.
    interval: u64,
}

/// How long to wait between polls when the provider doesn't say, and what each `slow_down` adds (RFC 8628 §3.5).
const DEFAULT_INTERVAL: u64 = 5;

/// Asks the provider for a device code (RFC 8628). Fails with [`AuthError::NoDeviceFlow`] when the provider has no
/// device authorization endpoint.
pub async fn start_device(
    provider: &ApiClient,
    endpoints: &Endpoints,
    settings: &ServerSettings,
) -> Result<DeviceStart, AuthError> {
    let url = endpoints.device.clone().ok_or_else(|| AuthError::NoDeviceFlow {
        issuer: settings.provider_issuer.clone(),
    })?;
    let form = [
        ("client_id", settings.provider_client_id.as_str()),
        ("scope", settings.scopes.as_str()),
    ];
    let answer = match provider.post_form_url::<DeviceAnswer>(url, &form).await {
        Ok(answer) => answer.value,
        // A provider that lists the endpoint but hasn't allowed the device grant for this client.
        Err(ClientError::OAuthRefused { refusal, .. }) if refusal.error == "unauthorized_client" => {
            return Err(AuthError::NoDeviceFlow {
                issuer: settings.provider_issuer.clone(),
            });
        }
        Err(err) => return Err(err.into()),
    };
    Ok(DeviceStart {
        device_code: answer.device_code,
        user_code: answer.user_code,
        verification_uri: answer.verification_uri,
        interval: answer
            .interval
            .and_then(|seconds| u64::try_from(seconds).ok())
            .unwrap_or(DEFAULT_INTERVAL),
    })
}

/// Polls the token endpoint until the person has approved `start`, and returns the tokens, issued at the time `now`
/// gives when they arrive. The provider's other refusals, such as `access_denied` or `expired_token` once the code runs
/// out, come back as [`ClientError::OAuthRefused`] for the command to tell. A provider that can't be reached is asked
/// again, less often, as RFC 8628 §3.5 says, until it answers.
pub async fn poll_device(
    provider: &ApiClient,
    endpoints: &Endpoints,
    settings: &ServerSettings,
    start: &DeviceStart,
    now: impl Fn() -> i64,
) -> Result<ProviderTokens, AuthError> {
    let form = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ("device_code", start.device_code.as_str()),
        ("client_id", settings.provider_client_id.as_str()),
    ];
    let mut interval = start.interval;
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        match provider
            .post_form_url::<TokenAnswer>(endpoints.token.clone(), &form)
            .await
        {
            Ok(answer) => {
                return answer
                    .value
                    .into_tokens(now(), None)
                    .map_err(|what| AuthError::ProviderIncomplete { what });
            }
            Err(ClientError::OAuthRefused { refusal, .. }) if refusal.error == "authorization_pending" => {}
            Err(ClientError::OAuthRefused { refusal, .. }) if refusal.error == "slow_down" => {
                interval += DEFAULT_INTERVAL;
            }
            Err(ClientError::Unreachable { source, .. }) => {
                tracing::warn!(error = %source, "can't reach the identity provider; asking again later");
                interval += DEFAULT_INTERVAL;
            }
            Err(err) => return Err(token_error(err)),
        }
    }
}

/// Ends the sign-in `refresh_token` belongs to, at the provider's revocation endpoint `url`.
pub async fn revoke(
    provider: &ApiClient,
    url: Url,
    settings: &ServerSettings,
    refresh_token: &str,
) -> Result<(), ClientError> {
    let form = [
        ("token", refresh_token),
        ("token_type_hint", "refresh_token"),
        ("client_id", settings.provider_client_id.as_str()),
    ];
    provider.post_form_url_for_no_content(url, &form).await
}

/// The credential of a request signed in with `tokens`.
pub fn credential(settings: &ServerSettings, tokens: &ProviderTokens) -> Result<Credential, ClientError> {
    Credential::provider(
        &settings.id_token_header,
        &tokens.id_token,
        settings.access_token_header.as_deref(),
        &tokens.access_token,
    )
}

/// When the tokens issued at `now` (seconds since the Unix epoch) stop being good: the earlier of the ID token's own
/// `exp` and the access token's lifetime, whichever the answer has. Without either, or with an ID token that can't be
/// read, `now`: the tokens are stale at once, and the next command refreshes them.
fn expires_at(id_token: &str, expires_in: Option<i64>, now: i64) -> i64 {
    [
        id_token_expiry(id_token),
        expires_in.map(|lifetime| now.saturating_add(lifetime)),
    ]
    .into_iter()
    .flatten()
    .min()
    .unwrap_or(now)
}

/// The `exp` claim of the ID token, read from its payload without checking the token.
fn id_token_expiry(id_token: &str) -> Option<i64> {
    let payload = id_token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()?
        .get("exp")?
        .as_i64()
}

/// The credential for a request to the server `key`, signed in at the identity provider `provider` is a client of:
/// the stored tokens while they're fresh, or new ones from refreshing, which are saved before they're used.
///
/// Fails with [`AuthError::NotSignedIn`] when there is no sign-in to the provider, or the provider refuses the
/// refresh or answers without an ID token, and the sign-in is forgotten. A provider that can't be reached is
/// [`ClientError::Unreachable`], and the sign-in is kept.
pub async fn provider_access(
    store: &Arc<dyn TokenStore>,
    lock_dir: &std::path::Path,
    provider: &ApiClient,
    settings: &ServerSettings,
    key: &str,
    now: i64,
) -> Result<Credential, AuthError> {
    let not_signed_in = || AuthError::NotSignedIn { server: key.to_owned() };
    // As for Upheap's own tokens: only a read under the lock can say there is no sign-in.
    if let Some(SignIn::Provider { provider: stored }) = load_tokens(store, key).await?
        && stored.is_fresh(now)
    {
        return Ok(credential(settings, &stored)?);
    }
    let _lock = lock_tokens(lock_dir).await?;
    // Another `upheap` may have refreshed while this one waited for the lock.
    let Some(SignIn::Provider { provider: stored }) = load_tokens(store, key).await? else {
        return Err(not_signed_in());
    };
    if stored.is_fresh(now) {
        return Ok(credential(settings, &stored)?);
    }
    let endpoints = discover(provider).await?;
    endpoints.check_hosts(provider.server(), &settings.provider_hosts)?;
    let form = TokenForm {
        grant_type: "refresh_token",
        client_id: &settings.provider_client_id,
        code: None,
        redirect_uri: None,
        code_verifier: None,
        refresh_token: Some(&stored.refresh_token),
    };
    let answer = match provider
        .post_form_url::<TokenAnswer>(endpoints.token.clone(), &form)
        .await
    {
        Ok(answer) => answer.value,
        Err(ClientError::OAuthRefused { refusal, .. }) => {
            tracing::info!(error = %refusal.error, "refresh token refused; forgetting the sign-in");
            delete_tokens(store, key).await?;
            return Err(not_signed_in());
        }
        Err(err) => return Err(token_error(err)),
    };
    let rotated = answer
        .refresh_token
        .as_ref()
        .is_some_and(|new| *new != stored.refresh_token);
    let Ok(fresh) = answer.into_tokens(now, Some(stored.refresh_token)) else {
        tracing::info!("the refresh brought no ID token; forgetting the sign-in");
        delete_tokens(store, key).await?;
        return Err(not_signed_in());
    };
    let credential = credential(settings, &fresh)?;
    if let Err(err) = save_tokens(
        store,
        key,
        &SignIn::Provider {
            provider: fresh.clone(),
        },
    )
    .await
    {
        // A provider that didn't rotate the refresh token left the stored one good: keep it, and the next command
        // refreshes again.
        if !rotated {
            return Err(AuthError::RefreshNotKept(err));
        }
        // The old refresh token is spent and the new one can't be kept: nobody can use this sign-in again, so end it.
        if let Some(url) = endpoints.revocation
            && let Err(revoke_err) = revoke(provider, url, settings, &fresh.refresh_token).await
        {
            tracing::warn!(error = %revoke_err, "can't revoke the refreshed sign-in that couldn't be kept");
        }
        if let Err(delete_err) = delete_tokens(store, key).await {
            tracing::warn!(error = %delete_err, "can't forget the sign-in that couldn't be kept");
        }
        return Err(AuthError::RefreshNotKept(err));
    }
    tracing::debug!("refreshed the provider's tokens");
    Ok(credential)
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    /// An ID token whose payload says `payload`, as unsigned as the CLI would read it.
    fn id_token(payload: &str) -> String {
        format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode(payload))
    }

    #[gtest]
    fn the_tokens_expire_at_the_earlier_of_the_id_tokens_exp_and_the_lifetime() {
        let token = id_token(r#"{"exp": 1500}"#);

        // The lifetime is longer than the ID token's, and then shorter.
        expect_that!(expires_at(&token, Some(3600), 1000), eq(1500));
        expect_that!(expires_at(&token, Some(100), 1000), eq(1100));
        expect_that!(expires_at(&token, None, 1000), eq(1500));
    }

    #[gtest]
    fn the_lifetime_is_read_from_a_number_or_a_string_and_ignored_otherwise() {
        let read = |expires_in: &str| {
            serde_json::from_str::<TokenAnswer>(&format!(r#"{{"access_token":"a","expires_in":{expires_in}}}"#))
                .map(|answer| answer.expires_in)
                .ok()
        };

        expect_that!(read("3600"), eq(Some(Some(3600))));
        expect_that!(read(r#""3600""#), eq(Some(Some(3600))));
        expect_that!(read(r#""soon""#), eq(Some(None)));
        expect_that!(read("null"), eq(Some(None)));
        expect_that!(read("[1]"), eq(Some(None)));
    }

    #[gtest]
    fn an_id_token_that_cant_be_read_leaves_the_lifetime_or_now() {
        for unreadable in ["not-a-jwt", "a.b.c", &id_token("{}"), &id_token(r#"{"exp":"soon"}"#)] {
            expect_that!(expires_at(unreadable, Some(100), 1000), eq(1100), "{unreadable}");
            expect_that!(expires_at(unreadable, None, 1000), eq(1000), "{unreadable}");
        }
    }

    #[gtest]
    fn the_authorization_url_carries_the_pkce_challenge_and_the_loopback() -> googletest::Result<()> {
        let endpoints = Endpoints {
            authorization: Url::parse("https://sso.example.test/auth?tenant=a")?,
            token: Url::parse("https://sso.example.test/token")?,
            revocation: None,
            device: None,
        };
        let settings = ServerSettings {
            provider_issuer: "https://sso.example.test".to_owned(),
            provider_client_id: "upheap-cli".to_owned(),
            id_token_header: DEFAULT_ID_TOKEN_HEADER.to_owned(),
            access_token_header: None,
            scopes: DEFAULT_SCOPES.to_owned(),
            client_cert: None,
            client_key: None,
            client_cert_for_provider: false,
            provider_hosts: Vec::new(),
        };
        let pkce = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".to_owned());

        let url = authorize_url(&endpoints, &settings, "http://127.0.0.1:5000/callback", &pkce, "s");

        let query: std::collections::BTreeMap<_, _> = url.query_pairs().into_owned().collect();
        verify_that!(url.path(), eq("/auth"))?;
        verify_that!(query["tenant"], eq("a"))?;
        verify_that!(query["response_type"], eq("code"))?;
        verify_that!(query["client_id"], eq("upheap-cli"))?;
        verify_that!(query["redirect_uri"], eq("http://127.0.0.1:5000/callback"))?;
        verify_that!(query["scope"], eq(DEFAULT_SCOPES))?;
        verify_that!(
            query["code_challenge"],
            eq("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
        )?;
        verify_that!(query["code_challenge_method"], eq("S256"))?;
        verify_that!(query.contains_key("nonce"), eq(false))
    }

    fn endpoints(authorization: &str, token: &str, revocation: Option<&str>) -> googletest::Result<Endpoints> {
        Ok(Endpoints {
            authorization: Url::parse(authorization)?,
            token: Url::parse(token)?,
            revocation: revocation.map(Url::parse).transpose()?,
            device: None,
        })
    }

    #[gtest]
    fn an_endpoint_must_be_https_or_http_on_this_machine() -> googletest::Result<()> {
        for refused in [
            "file:///etc/passwd",
            "smb://host/share",
            "http://sso.example.test/token",
        ] {
            verify_that!(check_scheme(Url::parse(refused)?), err(anything()))?;
        }
        for accepted in [
            "https://other.example.test/token",
            "http://127.0.0.1:8080/token",
            "http://localhost/token",
        ] {
            verify_that!(check_scheme(Url::parse(accepted)?), ok(anything()))?;
        }
        Ok(())
    }

    #[gtest]
    fn the_other_hosts_are_sorted_and_without_repeats() -> googletest::Result<()> {
        let issuer = Url::parse("https://sso.example.test/realm")?;
        let endpoints = endpoints(
            "https://sso.example.test/auth",
            "https://z.example.test:8443/token",
            Some("https://z.example.test/revoke"),
        )?;
        let device = Endpoints {
            device: Some(Url::parse("https://a.example.test/device")?),
            ..endpoints
        };

        verify_that!(
            device.other_hosts(&issuer),
            elements_are![eq("a.example.test"), eq("z.example.test")]
        )?;
        verify_that!(
            self::endpoints("https://sso.example.test/auth", "https://sso.example.test/token", None)?
                .other_hosts(&issuer),
            is_empty()
        )
    }

    #[gtest]
    fn an_endpoint_on_a_host_not_recorded_is_refused() -> googletest::Result<()> {
        let issuer = Url::parse("https://sso.example.test/realm")?;
        let recorded = ["oauth.example.test".to_owned()];
        let known = endpoints(
            "https://sso.example.test/auth",
            "https://oauth.example.test/token",
            None,
        )?;
        let moved = endpoints(
            "https://sso.example.test/auth",
            "https://oauth.example.test/token",
            Some("https://evil.example.test/revoke"),
        )?;

        verify_that!(known.check_hosts(&issuer, &recorded), ok(anything()))?;
        verify_that!(
            moved.check_hosts(&issuer, &recorded),
            err(matches_pattern!(AuthError::ProviderEndpoint {
                url: eq("https://evil.example.test/revoke"),
                reason: anything(),
            }))
        )
    }
}
