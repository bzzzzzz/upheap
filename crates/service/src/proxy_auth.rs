//! Checking the ID token an SSO proxy forwards in a header.
//!
//! Behind such a proxy every request carries the person's signed ID token, so [`ProxyAuth::verify`] runs per request:
//! signature against the issuer's keys, issuer, audience, expiry and not-before, each with [`LEEWAY`] and all against
//! the `now` the caller passes, never the system clock. The keys are fetched through discovery on first use and kept
//! in memory. A token signed by a key we don't have makes one refetch, and only when the last fetch is at least
//! [`LEEWAY`] old, so forged key IDs can't make the server hammer the issuer. A fetch that fails counts as a fetch,
//! and leaves the keys we have in place. A fetch holds only its own lock, so checks against the keys we have never
//! wait on an issuer that is slow to answer.
//!
//! A token that passed is remembered by its hash until it expires, so a page that makes a dozen requests checks one
//! signature. There is one entry per live token, which is about the number of people active within a token's
//! lifetime on this instance: fine for the hundreds to low thousands Upheap serves, so the cache has no size limit.
//!
//! Nothing here logs a token.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex as StdMutex, PoisonError, RwLock};

use chrono::{DateTime, Utc};
use domain::{Duration, Timestamp};
use openidconnect::core::{CoreIdToken, CoreIdTokenVerifier, CoreJsonWebKeySet, CoreProviderMetadata};
use openidconnect::{ClaimsVerificationError, ClientId, IssuerUrl, Nonce, SignatureVerificationError};
use reqwest::header::HeaderName;
use tokio::sync::Mutex;
use tracing::Instrument;

use crate::auth::sha256_hex;
use crate::group_teams::token_payload;
use crate::oidc::{IdentityClaims, discovery_kind, http_client};

/// The claim the provider's groups are read from when the operator names none.
const DEFAULT_GROUPS_CLAIM: &str = "groups";

/// The claim identities are keyed on when the operator names none.
const DEFAULT_SUBJECT_CLAIM: &str = "sub";

/// How far the proxy's clock and ours may differ, and the least time between two fetches of the issuer's keys.
const LEEWAY: Duration = Duration::from_minutes(1);

/// The proxy, from the operator's configuration (configuration.md).
#[derive(Clone)]
pub struct ProxyAuth {
    /// The request header the proxy puts the ID token in, in lowercase.
    header: HeaderName,
    /// As configured, trailing `/` included: the ID token's `iss` must equal it byte for byte, and accounts are keyed
    /// by it.
    issuer: IssuerUrl,
    /// The `aud` the ID token must name.
    audience: ClientId,
    /// The ID token claim that lists the person's groups.
    groups_claim: String,
    /// The ID token claim an account is keyed on.
    subject_claim: String,
    /// Follows no redirects and gives up after a few seconds, as the sign-in provider's does.
    http: reqwest::Client,
    keys: Arc<RwLock<Keys>>,
    /// Held by a fetch of the keys, so that concurrent ones make a single request.
    fetching: Arc<Mutex<()>>,
    claims: Arc<StdMutex<HashMap<String, Cached>>>,
}

impl std::fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyAuth")
            .field("header", &self.header)
            .field("issuer", &self.issuer.as_str())
            .field("audience", &self.audience.as_str())
            .field("groups_claim", &self.groups_claim)
            .field("subject_claim", &self.subject_claim)
            .finish_non_exhaustive()
    }
}

/// The issuer's keys, and when we last asked for them.
#[derive(Default)]
struct Keys {
    jwks: Option<Arc<CoreJsonWebKeySet>>,
    /// When the last fetch was made, failed or not.
    fetched_at: Option<Timestamp>,
}

/// The claims of a token that passed, until it expires.
struct Cached {
    /// When the token expires, in milliseconds since the Unix epoch.
    expires_at: i64,
    claims: IdentityClaims,
}

/// Why the proxy's configuration can't be used.
#[derive(Debug, thiserror::Error)]
pub enum ProxyAuthSettingsError {
    #[error("the header name is not valid")]
    Header(#[source] reqwest::header::InvalidHeaderName),
    #[error("the issuer is not a valid URL")]
    Issuer(#[source] openidconnect::url::ParseError),
    #[error("can't build the HTTP client")]
    HttpClient(#[source] reqwest::Error),
}

/// Why a token wasn't accepted.
#[derive(Debug, thiserror::Error)]
pub enum ProxyAuthError {
    /// The token is not good. The reason is for the log and never holds the token.
    #[error("the ID token is not valid: {0}")]
    Invalid(&'static str),
    /// The issuer's keys are needed and can't be fetched, so no token can be told good or bad.
    #[error("the issuer's keys can't be fetched: {0}")]
    IssuerUnavailable(&'static str),
}

impl ProxyAuth {
    /// Checks the configuration and builds the HTTP client. Makes no request. `issuer` is used exactly as given.
    pub fn new(header: &str, issuer: &str, audience: &str) -> Result<Self, ProxyAuthSettingsError> {
        Ok(Self {
            header: HeaderName::from_bytes(header.as_bytes()).map_err(ProxyAuthSettingsError::Header)?,
            issuer: IssuerUrl::new(issuer.to_owned()).map_err(ProxyAuthSettingsError::Issuer)?,
            audience: ClientId::new(audience.to_owned()),
            groups_claim: DEFAULT_GROUPS_CLAIM.to_owned(),
            subject_claim: DEFAULT_SUBJECT_CLAIM.to_owned(),
            http: http_client().map_err(ProxyAuthSettingsError::HttpClient)?,
            keys: Arc::default(),
            fetching: Arc::default(),
            claims: Arc::default(),
        })
    }

    /// Reads groups from the ID token claim `claim` instead of `groups`. Blank means `groups`.
    #[must_use]
    pub fn with_groups_claim(mut self, claim: &str) -> Self {
        let claim = claim.trim();
        self.groups_claim = if claim.is_empty() { DEFAULT_GROUPS_CLAIM } else { claim }.to_owned();
        self
    }

    /// Keys accounts on the ID token claim `claim` instead of `sub`. Blank means `sub`.
    #[must_use]
    pub fn with_subject_claim(mut self, claim: &str) -> Self {
        let claim = claim.trim();
        self.subject_claim = if claim.is_empty() { DEFAULT_SUBJECT_CLAIM } else { claim }.to_owned();
        self
    }

    pub fn header(&self) -> &HeaderName {
        &self.header
    }

    /// The issuer exactly as configured: the key of every account.
    pub fn issuer(&self) -> &str {
        self.issuer.as_str()
    }

    pub fn subject_claim(&self) -> &str {
        &self.subject_claim
    }

    pub fn groups_claim(&self) -> &str {
        &self.groups_claim
    }

    /// Checks the signature, issuer, audience, expiry and not-before of `token`, as of `now`, and returns what it
    /// says. A token expired less than a minute ago, or valid from less than a minute from now, passes. The nonce is
    /// not checked: the proxy's sign-in owned it.
    pub async fn verify(&self, token: &str, now: Timestamp) -> Result<IdentityClaims, ProxyAuthError> {
        let hash = sha256_hex(token);
        if let Some(cached) = self.cached(&hash, now) {
            return Ok(cached);
        }
        let jwks = self.jwks(now, false).await?;
        let checked = match self.check(token, &jwks, now) {
            Err(Failure::UnknownKey) => self.check(token, &*self.jwks(now, true).await?, now),
            checked => checked,
        };
        let (expires_at, claims) = checked.map_err(Failure::into_error)?;
        self.remember(hash, expires_at, claims.clone(), now);
        Ok(claims)
    }

    /// What a token that passed said, while `now` is before its expiry and the leeway.
    fn cached(&self, hash: &str, now: Timestamp) -> Option<IdentityClaims> {
        let cache = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .get(hash)
            .filter(|cached| now.as_millis() < cached.expires_at + LEEWAY.as_millis())
            .map(|cached| cached.claims.clone())
    }

    /// Keeps `claims` until `expires_at`, and drops what is past its expiry and the leeway.
    fn remember(&self, hash: String, expires_at: i64, claims: IdentityClaims, now: Timestamp) {
        let mut cache = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|_, cached| now.as_millis() < cached.expires_at + LEEWAY.as_millis());
        cache.insert(hash, Cached { expires_at, claims });
    }

    /// The issuer's keys, fetched when there are none or when `refetch` asks, and in both cases only when the last
    /// fetch is at least [`LEEWAY`] before `now`.
    async fn jwks(&self, now: Timestamp, refetch: bool) -> Result<Arc<CoreJsonWebKeySet>, ProxyAuthError> {
        if !refetch && let Some(jwks) = self.read_keys().jwks {
            return Ok(jwks);
        }
        let fetching = Arc::clone(&self.fetching).lock_owned().await;
        // Read again: a fetch that held the lock before may have brought what is needed.
        let Keys { jwks, fetched_at } = self.read_keys();
        let due = fetched_at.is_none_or(|at| now.since(at) >= LEEWAY);
        let wanted = refetch || jwks.is_none();
        if !(due && wanted) {
            return jwks.ok_or(ProxyAuthError::IssuerUnavailable("keys not fetched lately"));
        }
        // The fetch runs in its own task, holding the lock, so a request that goes away mid-fetch can't cancel it:
        // its outcome is always kept and counted, and neither leaves the next minute without keys nor lets the next
        // forged key ID fetch again at once.
        let (issuer, http, keys) = (self.issuer.clone(), self.http.clone(), Arc::clone(&self.keys));
        let fetch = tokio::spawn(
            async move {
                let _fetching = fetching;
                let fetched = CoreProviderMetadata::discover_async(issuer, &http)
                    .await
                    .map(|metadata| Arc::new(metadata.jwks().clone()))
                    .map_err(|error| {
                        let kind = discovery_kind(&error);
                        tracing::warn!(kind, "proxy sign-in keys not fetched: discovery failed");
                        ProxyAuthError::IssuerUnavailable(kind)
                    });
                let mut keys = keys.write().unwrap_or_else(PoisonError::into_inner);
                keys.fetched_at = Some(now);
                if let Ok(jwks) = &fetched {
                    keys.jwks = Some(Arc::clone(jwks));
                }
                fetched
            }
            .in_current_span(),
        );
        fetch.await.unwrap_or_else(|error| {
            tracing::error!(panicked = error.is_panic(), "proxy sign-in key fetch stopped");
            Err(ProxyAuthError::IssuerUnavailable("the fetch stopped"))
        })
    }

    fn read_keys(&self) -> Keys {
        let keys = self.keys.read().unwrap_or_else(PoisonError::into_inner);
        Keys {
            jwks: keys.jwks.clone(),
            fetched_at: keys.fetched_at,
        }
    }
}

/// Why a check failed.
enum Failure {
    /// The token names a key the keys we have don't hold.
    UnknownKey,
    Refused(&'static str),
}

impl Failure {
    fn into_error(self) -> ProxyAuthError {
        match self {
            Self::UnknownKey => ProxyAuthError::Invalid("unknown signing key"),
            Self::Refused(reason) => ProxyAuthError::Invalid(reason),
        }
    }
}

impl ProxyAuth {
    /// Checks `token` against `jwks`, as of `now`, and returns when it expires in milliseconds since the Unix epoch
    /// with what it says. The signature was checked, so the payload can be read as it is.
    fn check(&self, token: &str, jwks: &CoreJsonWebKeySet, now: Timestamp) -> Result<(i64, IdentityClaims), Failure> {
        let out_of_range = Failure::Refused("time out of range");
        // The crate refuses a token when its clock is at or past `exp`, so a clock a minute behind is the leeway.
        let lagging = now
            .checked_sub(LEEWAY)
            .and_then(|at| DateTime::<Utc>::from_timestamp_millis(at.as_millis()))
            .ok_or(out_of_range)?;
        let verifier = CoreIdTokenVerifier::new_public_client(self.audience.clone(), self.issuer.clone(), jwks.clone())
            .set_time_fn(move || lagging);
        let id_token = CoreIdToken::from_str(token).map_err(|_| Failure::Refused("not an ID token"))?;
        let claims = id_token
            .claims(&verifier, |_: Option<&Nonce>| Ok(()))
            .map_err(|error| match error {
                ClaimsVerificationError::SignatureVerification(SignatureVerificationError::NoMatchingKey) => {
                    Failure::UnknownKey
                }
                // Told apart in the log, since a wrong audience or issuer setting refuses every request.
                ClaimsVerificationError::InvalidAudience(_) => Failure::Refused("wrong audience"),
                ClaimsVerificationError::InvalidIssuer(_) => Failure::Refused("wrong issuer"),
                ClaimsVerificationError::Expired(_) => Failure::Refused("expired"),
                ClaimsVerificationError::SignatureVerification(_) => Failure::Refused("bad signature"),
                _ => Failure::Refused("ID token not valid"),
            })?;
        // The crate doesn't check `nbf`.
        let nbf = token_payload(token).and_then(|payload| payload.get("nbf").and_then(serde_json::Value::as_f64));
        if nbf.is_some_and(|nbf| nbf * 1000.0 > (now.as_millis() + LEEWAY.as_millis()) as f64) {
            return Err(Failure::Refused("the ID token is not valid yet"));
        }
        let identity = IdentityClaims::read(claims, token.to_owned(), &self.subject_claim, Some(&self.groups_claim))
            .ok_or(Failure::Refused("the ID token has no usable subject claim"))?;
        Ok((claims.expiration().timestamp_millis(), identity))
    }
}
