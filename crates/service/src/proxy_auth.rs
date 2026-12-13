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
//! Every request without a bearer token is signed in from that token: [`Services::authenticate_proxy`] finds the
//! account by the issuer and the subject, and syncs the person's groups in one transaction until that sync has
//! succeeded once for the token. Whether it has is kept on the token's remembered entry, and only that sync sets it:
//! the username step checks tokens too, and a token it remembered is still synced on its first sign-in. A sync that
//! fails (a database error, an account turned off) is tried again on the next request with the token; an account
//! already refused is checked first, so it doesn't take the teams' locks on every request. Concurrent requests with
//! one token not synced yet may each sync, which is safe, since the sync is idempotent.
//!
//! The `upheap` command-line client may sign in at the identity provider itself, and then sends its own ID token, whose
//! audience is the client's public client ID, in its own header. When the operator turns that on ([`CliSignIn`]), such
//! a token is checked like the proxy's: the same issuer, keys, expiry, cache and account lookup. Each header takes
//! only its own audience: the client's token is accepted only in its header, for the client's ID, and the proxy's only
//! in the proxy's, for the proxy's, so a token the client holds can't pass as the proxy's.
//!
//! Nothing here logs a token.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, Mutex as StdMutex, PoisonError, RwLock};

use chrono::{DateTime, Utc};
use domain::UserId;
use domain::handle::Handle;
use domain::text::Name;
use domain::user::User;
use domain::validation::Field;
use domain::{Duration, Timestamp};
use openidconnect::core::{CoreIdToken, CoreIdTokenVerifier, CoreJsonWebKeySet, CoreProviderMetadata};
use openidconnect::{ClaimsVerificationError, ClientId, IssuerUrl, Nonce, SignatureVerificationError};
use reqwest::header::{AUTHORIZATION, COOKIE, HeaderMap, HeaderName};
use store::oidc_sign_ins::VerifiedIdentity;
use store::{StoreError, TransactionTrait};
use tokio::sync::Mutex;
use tracing::Instrument;

use crate::auth::sha256_hex;
use crate::group_teams::{Groups, token_payload};
use crate::oidc::{IdentityClaims, IdentityRefusal, NewIdentity, OidcPending, discovery_kind, http_client};
use crate::{Principal, ServiceError, Services};

/// The claim the provider's groups are read from when the operator names none.
const DEFAULT_GROUPS_CLAIM: &str = "groups";

/// The claim identities are keyed on when the operator names none.
const DEFAULT_SUBJECT_CLAIM: &str = "sub";

/// How far the proxy's clock and ours may differ, and the least time between two fetches of the issuer's keys.
const LEEWAY: Duration = Duration::from_minutes(1);

/// Which header a token came in, and so which audience it must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    /// The proxy's header: the proxy's audience.
    Proxy,
    /// The command-line client's ID token header: the client's ID.
    Cli,
}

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
    /// Where Sign out sends the browser, when the operator set it.
    logout_url: Option<String>,
    /// Set when the `upheap` command-line client may sign in with its own ID token.
    cli: Option<CliSignIn>,
    /// Follows no redirects and gives up after a few seconds, as the sign-in provider's does.
    http: reqwest::Client,
    keys: Arc<RwLock<Keys>>,
    /// Held by a fetch of the keys, so that concurrent ones make a single request.
    fetching: Arc<Mutex<()>>,
    claims: Arc<StdMutex<HashMap<String, Cached>>>,
}

/// How the `upheap` command-line client signs in behind the proxy, from the operator's configuration.
#[derive(Clone, Debug)]
pub struct CliSignIn {
    /// The client's public client ID: the `aud` its ID token must have.
    pub client_id: ClientId,
    /// The request header the client puts its ID token in, in lowercase.
    pub id_token_header: HeaderName,
    /// The header the proxy expects the client's access token in. The server never reads it; the client is told it.
    pub access_token_header: Option<HeaderName>,
    /// The scopes the client asks for.
    pub scopes: String,
}

/// The text of header `name`, when it has some.
fn text<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.trim().is_empty())
}

impl std::fmt::Debug for ProxyAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyAuth")
            .field("header", &self.header)
            .field("issuer", &self.issuer.as_str())
            .field("audience", &self.audience.as_str())
            .field("groups_claim", &self.groups_claim)
            .field("subject_claim", &self.subject_claim)
            .field("logout_url", &self.logout_url)
            .field("cli", &self.cli)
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
    /// The audience it passed for.
    audience: Audience,
    /// When the token expires, in milliseconds since the Unix epoch.
    expires_at: i64,
    claims: IdentityClaims,
    /// Whether a sign-in's sync of the person's groups has succeeded for this token.
    synced: bool,
}

/// Why the proxy's configuration can't be used.
#[derive(Debug, thiserror::Error)]
pub enum ProxyAuthSettingsError {
    #[error("the header name is not valid")]
    Header(#[source] reqwest::header::InvalidHeaderName),
    #[error("the header name can't be Authorization or Cookie")]
    ReservedHeader,
    #[error("the command-line client's ID token header name is not valid")]
    CliIdTokenHeader(#[source] reqwest::header::InvalidHeaderName),
    #[error("the command-line client's ID token header name can't be Authorization or Cookie")]
    CliIdTokenHeaderReserved,
    #[error("the command-line client's ID token header name must differ from the proxy's")]
    CliIdTokenHeaderIsProxys,
    #[error("the command-line client's client ID must differ from the proxy's audience")]
    CliClientIdIsProxys,
    #[error("the command-line client's access token header name is not valid")]
    CliAccessTokenHeader(#[source] reqwest::header::InvalidHeaderName),
    #[error("the issuer is not a valid URL")]
    Issuer(#[source] openidconnect::url::ParseError),
    #[error("can't build the HTTP client")]
    HttpClient(#[source] reqwest::Error),
}

/// A token that passed.
#[derive(Debug)]
pub struct Verified {
    pub claims: IdentityClaims,
    /// Whether this call checked the signature, and not an earlier one that was remembered.
    pub new: bool,
    /// Whether a sign-in's sync of the person's groups has succeeded for this token.
    pub synced: bool,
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
        let header = HeaderName::from_bytes(header.as_bytes()).map_err(ProxyAuthSettingsError::Header)?;
        if header == AUTHORIZATION || header == COOKIE {
            return Err(ProxyAuthSettingsError::ReservedHeader);
        }
        Ok(Self {
            header,
            issuer: IssuerUrl::new(issuer.to_owned()).map_err(ProxyAuthSettingsError::Issuer)?,
            audience: ClientId::new(audience.to_owned()),
            groups_claim: DEFAULT_GROUPS_CLAIM.to_owned(),
            subject_claim: DEFAULT_SUBJECT_CLAIM.to_owned(),
            logout_url: None,
            cli: None,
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

    /// Where Sign out sends the browser, as given: the caller passes a checked absolute URL (configuration does).
    #[must_use]
    pub fn with_logout_url(mut self, url: &str) -> Self {
        self.logout_url = Some(url.to_owned());
        self
    }

    /// Lets the command-line client sign in with its own ID token, for audience `client_id`, in `id_token_header`.
    /// `id_token_header` can't be Authorization or Cookie, or the proxy's header. `client_id` can't be the proxy's
    /// audience, compared trimmed: every such token would pass in the proxy's header too, which the browser-only
    /// routes trust. `access_token_header` is only published, and must be a header name. The caller passes the scopes
    /// ready to publish.
    pub fn with_cli(
        mut self,
        client_id: &str,
        id_token_header: &str,
        access_token_header: Option<&str>,
        scopes: &str,
    ) -> Result<Self, ProxyAuthSettingsError> {
        let access_token_header = access_token_header
            .map(|name| HeaderName::from_bytes(name.as_bytes()).map_err(ProxyAuthSettingsError::CliAccessTokenHeader))
            .transpose()?;
        let id_token_header =
            HeaderName::from_bytes(id_token_header.as_bytes()).map_err(ProxyAuthSettingsError::CliIdTokenHeader)?;
        if id_token_header == AUTHORIZATION || id_token_header == COOKIE {
            return Err(ProxyAuthSettingsError::CliIdTokenHeaderReserved);
        }
        if id_token_header == self.header {
            return Err(ProxyAuthSettingsError::CliIdTokenHeaderIsProxys);
        }
        if client_id.trim() == self.audience.as_str().trim() {
            return Err(ProxyAuthSettingsError::CliClientIdIsProxys);
        }
        self.cli = Some(CliSignIn {
            client_id: ClientId::new(client_id.to_owned()),
            id_token_header,
            access_token_header,
            scopes: scopes.to_owned(),
        });
        Ok(self)
    }

    pub fn header(&self) -> &HeaderName {
        &self.header
    }

    pub fn cli(&self) -> Option<&CliSignIn> {
        self.cli.as_ref()
    }

    /// The ID token of a request, with the audience its header requires: the proxy's header when it holds text, else,
    /// when the command-line client may sign in, its header. A blank value is no value, so it falls through; a token
    /// that fails the check does not.
    pub fn token<'a>(&self, headers: &'a HeaderMap) -> Option<(&'a str, Audience)> {
        self.own_token(headers)
            .map(|token| (token, Audience::Proxy))
            .or_else(|| {
                let cli = self.cli.as_ref()?;
                text(headers, &cli.id_token_header).map(|token| (token, Audience::Cli))
            })
    }

    /// The ID token in the proxy's own header alone: what the browser-only routes read, so the command-line client's
    /// token can't reach them.
    pub fn own_token<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        text(headers, &self.header)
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

    pub fn logout_url(&self) -> Option<&str> {
        self.logout_url.as_deref()
    }

    /// Checks the signature, issuer, expiry and not-before of `token`, and that its audience is the one of the header
    /// it came in (`audience`), as of `now`, and returns what it says. A token remembered for the other audience is
    /// refused without a second check. A token expired less than a minute ago, or valid from less than a minute from
    /// now, passes. The nonce is not checked: the proxy's sign-in owned it. `new` says whether the token was checked
    /// now, or remembered.
    pub async fn verify(&self, token: &str, audience: Audience, now: Timestamp) -> Result<Verified, ProxyAuthError> {
        let hash = sha256_hex(token);
        if let Some((claims, passed_for, synced)) = self.cached(&hash, now) {
            return if passed_for == audience {
                Ok(Verified {
                    claims,
                    new: false,
                    synced,
                })
            } else {
                Err(Failure::WrongAudience.into_error())
            };
        }
        let jwks = self.jwks(now, false).await?;
        let checked = match self.check(token, &jwks, now, audience) {
            Err(Failure::UnknownKey) => self.check(token, &*self.jwks(now, true).await?, now, audience),
            checked => checked,
        };
        let (expires_at, claims) = checked.map_err(Failure::into_error)?;
        self.remember(hash, audience, expires_at, claims.clone(), now);
        Ok(Verified {
            claims,
            new: true,
            synced: false,
        })
    }

    /// Records that a sign-in's sync of the person's groups succeeded for `token`, so later requests with it skip the
    /// sync. Does nothing for a token that isn't remembered.
    pub(crate) fn mark_synced(&self, token: &str) {
        let mut cache = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = cache.get_mut(&sha256_hex(token)) {
            cached.synced = true;
        }
    }

    /// What a token that passed said, the audience it passed for, and whether it was synced, while `now` is before its
    /// expiry and the leeway.
    fn cached(&self, hash: &str, now: Timestamp) -> Option<(IdentityClaims, Audience, bool)> {
        let cache = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        cache
            .get(hash)
            .filter(|cached| now.as_millis() < cached.expires_at + LEEWAY.as_millis())
            .map(|cached| (cached.claims.clone(), cached.audience, cached.synced))
    }

    /// Keeps `claims`, and the `audience` they passed for, until `expires_at`, not synced yet, and drops what is past
    /// its expiry and the leeway. An entry a concurrent check left for the same token is kept, with its sync.
    fn remember(&self, hash: String, audience: Audience, expires_at: i64, claims: IdentityClaims, now: Timestamp) {
        let mut cache = self.claims.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|_, cached| now.as_millis() < cached.expires_at + LEEWAY.as_millis());
        cache.entry(hash).or_insert(Cached {
            audience,
            expires_at,
            claims,
            synced: false,
        });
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
    /// The token's `aud` is not the one asked for.
    WrongAudience,
    Refused(&'static str),
}

impl Failure {
    fn into_error(self) -> ProxyAuthError {
        match self {
            Self::UnknownKey => ProxyAuthError::Invalid("unknown signing key"),
            Self::WrongAudience => ProxyAuthError::Invalid("wrong audience"),
            Self::Refused(reason) => ProxyAuthError::Invalid(reason),
        }
    }
}

impl ProxyAuth {
    /// Checks `token` against `jwks` and `audience`, as of `now`: the `aud` must be the proxy's for [`Audience::Proxy`]
    /// and the client's ID for [`Audience::Cli`], which no token has when the client may not sign in. Returns when it
    /// expires in milliseconds since the Unix epoch with what it says. The signature was checked, so the payload can
    /// be read as it is.
    fn check(
        &self,
        token: &str,
        jwks: &CoreJsonWebKeySet,
        now: Timestamp,
        audience: Audience,
    ) -> Result<(i64, IdentityClaims), Failure> {
        let audience = match audience {
            Audience::Proxy => &self.audience,
            Audience::Cli => &self.cli.as_ref().ok_or(Failure::WrongAudience)?.client_id,
        };
        let out_of_range = Failure::Refused("time out of range");
        // The crate refuses a token when its clock is at or past `exp`, so a clock a minute behind is the leeway.
        let lagging = now
            .checked_sub(LEEWAY)
            .and_then(|at| DateTime::<Utc>::from_timestamp_millis(at.as_millis()))
            .ok_or(out_of_range)?;
        let verifier = CoreIdTokenVerifier::new_public_client(audience.clone(), self.issuer.clone(), jwks.clone())
            .set_time_fn(move || lagging);
        let id_token = CoreIdToken::from_str(token).map_err(|_| Failure::Refused("not an ID token"))?;
        let claims = id_token
            .claims(&verifier, |_: Option<&Nonce>| Ok(()))
            .map_err(|error| match error {
                ClaimsVerificationError::SignatureVerification(SignatureVerificationError::NoMatchingKey) => {
                    Failure::UnknownKey
                }
                // Told apart in the log, since a wrong audience or issuer setting refuses every request.
                ClaimsVerificationError::InvalidAudience(_) => Failure::WrongAudience,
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
        let mut identity =
            IdentityClaims::read(claims, token.to_owned(), &self.subject_claim, Some(&self.groups_claim))
                .ok_or(Failure::Refused("the ID token has no usable subject claim"))?;
        // An `iat` ahead of the clock would be kept as the newest synced and leave out the groups of every token issued
        // until then, so it counts as now.
        identity.issued_at = identity.issued_at.min(now.as_millis() + LEEWAY.as_millis());
        Ok((claims.expiration().timestamp_millis(), identity))
    }
}

impl Services {
    /// The sign-on proxy, if the operator set one.
    pub fn proxy_auth(&self) -> Option<&ProxyAuth> {
        self.settings.proxy_auth.as_ref()
    }

    fn proxy(&self) -> Result<&ProxyAuth, ServiceError> {
        self.proxy_auth().ok_or(ServiceError::NotFound)
    }

    /// Signs in the person the ID token `token` names, which came in the header of `audience`, for one request. Fails
    /// with [`ServiceError::ProxyAuthInvalid`] for a token that isn't good, [`ServiceError::ProxyIssuerUnavailable`]
    /// when the issuer's keys are needed and can't be had, and [`ServiceError::ProxyAccountNeeded`] when no account
    /// has the subject. Until a sign-in with the token has synced the person's groups and set their last sign-in, each
    /// one tries to; every request checks that the account isn't turned off or deactivated.
    pub async fn authenticate_proxy(&self, token: &str, audience: Audience) -> Result<Principal, ServiceError> {
        let proxy = self.proxy()?;
        let Verified { claims, synced, .. } = self.verify_proxy(proxy, token, audience).await?;
        let (user_id, moved_from) = self
            .find_proxy_account(proxy, &claims)
            .await?
            .ok_or(ServiceError::ProxyAccountNeeded)?;
        if synced {
            self.refuse_deactivated(&self.db, user_id).await?;
        } else {
            if moved_from.is_none() {
                // Without this, an account refused would take the teams' locks on every request until its token
                // expires. A move still runs the sync: it is kept even when the account is refused.
                self.refuse_deactivated(&self.db, user_id).await?;
            }
            self.sync_proxy_sign_in(proxy, user_id, moved_from, &claims).await?;
            proxy.mark_synced(token);
        }
        Ok(Principal {
            user_id,
            run: None,
            review: None,
            source: None,
        })
    }

    /// What the username step shows of the person the ID token `token` names, which came in the header of `audience`,
    /// and who has no account yet. [`ServiceError::NotFound`] when proxy mode is off or the person has an account.
    /// Fails with [`ServiceError::ProxySignInRefused`] when no account can be made for them.
    pub async fn load_proxy_pending(&self, token: &str, audience: Audience) -> Result<OidcPending, ServiceError> {
        let (_, verified, _) = self.new_proxy_identity(token, audience).await?;
        Ok(OidcPending {
            display_name: verified.display_name,
            email: verified.email,
        })
    }

    /// Makes the account of the person the ID token `token` names, which came in the header of `audience`, with the
    /// username they picked, as [`Services::register_oidc_user`] does, but opens no session: the next request is signed
    /// in by the header.
    pub async fn register_proxy_user(
        &self,
        token: &str,
        audience: Audience,
        username: &str,
    ) -> Result<User, ServiceError> {
        let (proxy, verified, issued_at) = self.new_proxy_identity(token, audience).await?;
        let username = Handle::parse(username, Field::Username)?;
        let team_name = Name::parse(verified.display_name.as_str())?;

        let now = self.now();
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let made = self
            .insert_identity_user(&txn, proxy.issuer(), &verified, username, team_name, now)
            .await?;
        // The groups were synced from this token, so an older one mustn't undo them.
        store::identities::advance_synced_issued_at(&txn, proxy.issuer(), &verified.subject, issued_at).await?;
        // As `open_session` does in `register_oidc_user`: a person SCIM deactivated is not registered.
        self.refuse_deactivated(&txn, made.user.id).await?;
        store::users::touch_last_sign_in(&txn, made.user.id, now).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(user_id = %made.user.id, team_id = %made.team.id, heap_id = %made.heap.id, "user registered through the sign-on proxy");
        Ok(made.user)
    }

    /// Checks `token` for `audience`, and logs why when it isn't good.
    async fn verify_proxy(&self, proxy: &ProxyAuth, token: &str, audience: Audience) -> Result<Verified, ServiceError> {
        proxy
            .verify(token, audience, self.now())
            .await
            .map_err(|error| match error {
                ProxyAuthError::Invalid(reason) => {
                    tracing::info!(reason, "proxy sign-in refused");
                    ServiceError::ProxyAuthInvalid
                }
                ProxyAuthError::IssuerUnavailable(_) => ServiceError::ProxyIssuerUnavailable,
            })
    }

    /// The account of the person `claims` names, and the previous subject it was found by when the identity still
    /// has to move to the configured subject claim.
    async fn find_proxy_account<'a>(
        &self,
        proxy: &ProxyAuth,
        claims: &'a IdentityClaims,
    ) -> Result<Option<(UserId, Option<&'a str>)>, ServiceError> {
        if let Some(user_id) = store::identities::find_identity_user(&self.db, proxy.issuer(), &claims.subject).await? {
            return Ok(Some((user_id, None)));
        }
        let Some(previous) = &claims.previous_subject else {
            return Ok(None);
        };
        // An identity made before the claim was configured is still keyed on the token's `sub`.
        let found = store::identities::find_identity_user(&self.db, proxy.issuer(), previous).await?;
        Ok(found.map(|user_id| (user_id, Some(previous.as_str()))))
    }

    /// The sign-in of a token not synced yet: syncs the person's groups, unless a token issued later was synced
    /// already, and sets their last sign-in, in one transaction. No personal-team lock: no session is opened, and
    /// every request checks deactivation.
    async fn sync_proxy_sign_in(
        &self,
        proxy: &ProxyAuth,
        user_id: UserId,
        moved_from: Option<&str>,
        claims: &IdentityClaims,
    ) -> Result<(), ServiceError> {
        let now = self.now();
        let groups = claims.groups.clone().filter(|_| !self.settings.group_teams.is_empty());
        if let Some(Groups::Unknown(reason)) = &groups {
            tracing::warn!(
                claim = proxy.groups_claim(),
                reason,
                "proxy sign-in has no usable groups; team memberships kept"
            );
        }
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        self.lock_group_teams(&txn).await?;
        if let Some(previous) = moved_from {
            // As in `finish_oidc_sign_in`: a subject newly linked to an account must not race a SCIM write to the
            // records that carry it, so a deactivation already pushed applies at this sign-in.
            store::scim::lock_users_by_external_id(&txn, &claims.subject).await?;
            store::scim::lock_external_id(&txn, &claims.subject).await?;
            store::identities::move_identity(&txn, proxy.issuer(), previous, &claims.subject).await?;
        }
        // A token issued before one already synced may still be valid, and would put back a membership the newer one
        // removed: its groups are left out. What SCIM pushed still applies, since it doesn't come from the token.
        let newest =
            store::identities::advance_synced_issued_at(&txn, proxy.issuer(), &claims.subject, claims.issued_at)
                .await?;
        let groups = groups.filter(|_| newest);
        self.sync_sign_in_groups(&txn, user_id, &claims.subject, groups, now)
            .await?;
        match self.refuse_deactivated(&txn, user_id).await {
            Ok(()) => {}
            Err(error @ ServiceError::AccountDeactivated) => {
                if moved_from.is_some() {
                    // The move is kept, as at the provider's sign-in: rolling it back would leave the identity out of
                    // reach of SCIM.
                    self.apply_scim_state_to_moved(&txn, &claims.subject, now).await?;
                    txn.commit().await.map_err(StoreError::from)?;
                } else {
                    // Nothing of this check is kept, not even the groups it brought.
                    txn.rollback().await.map_err(StoreError::from)?;
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        }
        store::users::touch_last_sign_in(&txn, user_id, now).await?;
        txn.commit().await.map_err(StoreError::from)?;
        tracing::info!(%user_id, "user signed in through the sign-on proxy");
        Ok(())
    }

    /// Checks `token` for `audience` and what the username step needs of a person who has no account: a verified email
    /// no account has, and a display name. Returns them with when the token was issued.
    async fn new_proxy_identity(
        &self,
        token: &str,
        audience: Audience,
    ) -> Result<(&ProxyAuth, VerifiedIdentity, i64), ServiceError> {
        let proxy = self.proxy()?;
        let Verified { claims, .. } = self.verify_proxy(proxy, token, audience).await?;
        if self.find_proxy_account(proxy, &claims).await?.is_some() {
            return Err(ServiceError::NotFound);
        }
        let issued_at = claims.issued_at;
        match self.new_identity(claims, None).await? {
            NewIdentity::Verified(identity) => Ok((proxy, identity, issued_at)),
            NewIdentity::Refused(IdentityRefusal { reason, log, .. }) => {
                tracing::info!(reason = reason.code(), "proxy sign-in refused: {log}");
                Err(ServiceError::ProxySignInRefused(reason))
            }
        }
    }
}
