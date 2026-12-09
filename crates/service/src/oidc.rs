//! Signing in through one OpenID Connect provider (architecture.md, Authentication and authorization).
//!
//! A sign-in starts with a cookie, and nothing stored: the `state`, nonce, PKCE verifier, return path and end time go
//! in the browser's `HttpOnly` cookie, and the `state` to the provider. The callback accepts the provider's answer
//! only when its `state` matches the cookie's and the cookie hasn't ended, has openidconnect exchange the code and
//! check the ID token, and then either opens a session for a known identity or keeps the verified name and email on
//! a row of `oidc_sign_ins`, keyed by the hash of the `state`, for the username step.
//!
//! The provider's discovery document and keys are fetched on the first start or callback that needs them, never at
//! startup, and kept for [`DISCOVERY_LIFETIME`], so anonymous starts can't make the server hit the provider at their
//! own rate. One lock covers the fetch, so starts that arrive together cause one fetch, and the fetch runs in its own
//! task, so a request that goes away can't cancel it and leave nothing kept. A failed fetch is logged once, and fails
//! the sign-ins that ask within [`RETRY_AFTER`] of it and have no fresh discovery to use, without asking the provider
//! again, so a provider that throttles or is down isn't asked again at the rate of the requests, and never stops the
//! server. Keys rotate, so an ID token signed by a key
//! the kept ones don't have fetches discovery again, as long as the last fetch is [`RETRY_AFTER`] old.
//!
//! With provider logout on, the ID token is kept with the session, and signing out fetches discovery again to build
//! the provider's logout URL from it (RP-initiated logout). Any failure there leaves a plain sign-out of Upheap.
//!
//! Identities are keyed on the configured subject claim of the ID token (`sub` unless the operator names another).
//!
//! Nothing here logs a token, a code, the client secret, the state or the verifier.

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use domain::handle::Handle;
use domain::oidc::{choose_display_name, is_app_path, pending_sign_in_ends_at};
use domain::text::Name;
use domain::user::{DisplayName, Email};
use domain::validation::Field;
use domain::{Duration, Timestamp};
use openidconnect::core::{CoreClient, CoreIdToken, CoreIdTokenClaims, CoreResponseType};
use openidconnect::{
    AuthenticationFlow, AuthorizationCode, ClaimsVerificationError, ClientId, ClientSecret, CsrfToken,
    EndpointMaybeSet, EndpointNotSet, EndpointSet, IssuerUrl, LogoutRequest, Nonce, PkceCodeChallenge,
    PkceCodeVerifier, PostLogoutRedirectUrl, ProviderMetadataWithLogout, RedirectUrl, Scope,
    SignatureVerificationError, TokenResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use store::oidc_sign_ins::{NewOidcSignIn, OidcSignIn, VerifiedIdentity};
use store::{ConnectionTrait, StoreError, TransactionTrait};
use tokio::sync::Mutex;
use tracing::Instrument;

use crate::auth::{SessionGrant, random_token, sha256_hex};
use crate::group_teams::{Groups, read_groups, token_payload};
use crate::personal::PersonalUser;
use crate::{ServiceError, Services};

/// The path the provider sends the person back to, after `BASE_URL`.
const CALLBACK_PATH: &str = "/api/v1/auth/oidc/callback";

/// How long the provider's discovery document and keys are kept.
const DISCOVERY_LIFETIME: Duration = Duration::from_minutes(5);

/// Discovery is fetched again for a rotated key, or after a failed fetch, only when the last fetch is this old.
const RETRY_AFTER: Duration = Duration::from_minutes(1);

/// The provider's answers are awaited this long.
const HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(10);

/// Sign-ins waiting for a username that ended are deleted this many at a time, by each new identity's callback.
const HOUSEKEEPING_BATCH: u64 = 10;

/// The claim the provider's groups are read from when the operator names none.
const DEFAULT_GROUPS_CLAIM: &str = "groups";

/// The claim identities are keyed on when the operator names none.
const DEFAULT_SUBJECT_CLAIM: &str = "sub";

/// The provider, from the operator's configuration (configuration.md).
#[derive(Clone, Debug)]
pub struct OidcSettings {
    /// As configured, trailing `/` included: the ID token's `iss` must equal it byte for byte, and identities are
    /// keyed by it.
    issuer: IssuerUrl,
    client_id: ClientId,
    /// Redacted in `Debug`.
    client_secret: ClientSecret,
    /// What is asked besides `openid`, which openidconnect always sends.
    scopes: Vec<String>,
    label: String,
    /// The ID token claim that lists the person's groups.
    groups_claim: String,
    /// The ID token claim an identity is keyed on.
    subject_claim: String,
    /// Whether signing out also ends the person's session at the provider.
    provider_logout: bool,
    /// `BASE_URL`, without a trailing slash: where a finished sign-in sends the browser.
    app_url: String,
    redirect_uri: RedirectUrl,
    /// Follows no redirects, which would open the server to SSRF through a provider's answers, and gives up after
    /// [`HTTP_TIMEOUT`].
    http: reqwest::Client,
    /// The provider's discovery, shared by every clone. The lock is held through a fetch, so requests that arrive
    /// together cause one.
    discovered: Arc<Mutex<Discovered>>,
}

/// What the last fetches of the provider's discovery brought.
#[derive(Debug, Default)]
struct Discovered {
    /// The last fetch that succeeded, with when it was made.
    fetched: Option<(ProviderMetadataWithLogout, Timestamp)>,
    /// The last fetch, when it failed, with when it was made.
    failed: Option<(DiscoveryFailed, Timestamp)>,
}

/// Why discovery couldn't be fetched.
#[derive(Clone, Copy, Debug)]
struct DiscoveryFailed {
    /// For the log, as [`discovery_kind`] says it.
    kind: &'static str,
    /// Whether the provider couldn't be reached, rather than answered with something unusable.
    unreachable: bool,
}

/// The client for the provider's answers: no redirects, which would open the server to SSRF, and [`HTTP_TIMEOUT`].
pub(crate) fn http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_TIMEOUT)
        .build()
}

/// Why the provider's configuration can't be used.
#[derive(Debug, thiserror::Error)]
pub enum OidcSettingsError {
    #[error("the issuer is not a valid URL")]
    Issuer(#[source] openidconnect::url::ParseError),
    #[error("the label is empty")]
    EmptyLabel,
    #[error("the redirect URI is not a valid URL")]
    RedirectUri(#[source] openidconnect::url::ParseError),
    #[error("can't build the HTTP client")]
    HttpClient(#[source] reqwest::Error),
}

impl OidcSettings {
    /// Checks the configuration and builds the HTTP client. Makes no request. `scopes` is what was asked besides
    /// `openid`, which is dropped if present. `app_url` is `BASE_URL` without a trailing slash.
    pub fn new(
        issuer: &str,
        client_id: &str,
        client_secret: &str,
        label: &str,
        scopes: &str,
        app_url: &str,
    ) -> Result<Self, OidcSettingsError> {
        let label = label.trim();
        if label.is_empty() {
            return Err(OidcSettingsError::EmptyLabel);
        }
        let http = http_client().map_err(OidcSettingsError::HttpClient)?;
        Ok(Self {
            issuer: IssuerUrl::new(issuer.to_owned()).map_err(OidcSettingsError::Issuer)?,
            client_id: ClientId::new(client_id.to_owned()),
            client_secret: ClientSecret::new(client_secret.to_owned()),
            scopes: scopes
                .split_whitespace()
                .filter(|scope| *scope != "openid")
                .map(str::to_owned)
                .collect(),
            label: label.to_owned(),
            groups_claim: DEFAULT_GROUPS_CLAIM.to_owned(),
            subject_claim: DEFAULT_SUBJECT_CLAIM.to_owned(),
            provider_logout: false,
            app_url: app_url.to_owned(),
            redirect_uri: RedirectUrl::new(format!("{app_url}{CALLBACK_PATH}"))
                .map_err(OidcSettingsError::RedirectUri)?,
            http,
            discovered: Arc::default(),
        })
    }

    /// Reads groups from the ID token claim `claim` instead of `groups`. Blank means `groups`.
    #[must_use]
    pub fn with_groups_claim(mut self, claim: &str) -> Self {
        let claim = claim.trim();
        self.groups_claim = if claim.is_empty() { DEFAULT_GROUPS_CLAIM } else { claim }.to_owned();
        self
    }

    /// Keys identities on the ID token claim `claim` instead of `sub`. Blank means `sub`.
    #[must_use]
    pub fn with_subject_claim(mut self, claim: &str) -> Self {
        let claim = claim.trim();
        self.subject_claim = if claim.is_empty() { DEFAULT_SUBJECT_CLAIM } else { claim }.to_owned();
        self
    }

    /// Keeps the ID token with the session, so signing out can end the person's session at the provider too.
    #[must_use]
    pub fn with_provider_logout(mut self, on: bool) -> Self {
        self.provider_logout = on;
        self
    }

    pub fn provider_logout(&self) -> bool {
        self.provider_logout
    }

    pub fn groups_claim(&self) -> &str {
        &self.groups_claim
    }

    pub fn subject_claim(&self) -> &str {
        &self.subject_claim
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }

    /// The issuer exactly as configured: the key of every identity.
    pub fn issuer(&self) -> &str {
        self.issuer.as_str()
    }
}

/// Why a sign-in was refused, which the sign-in page says in words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OidcRefusal {
    EmailTaken,
    EmailUnverified,
    ProviderRefused,
    SignInExpired,
    ProviderUnreachable,
    /// The provider deactivated the person over SCIM, but its sign-in still let them through.
    AccountDeactivated,
    /// An operator turned the account off.
    AccountTurnedOff,
}

/// What [`Services::new_identity`] found.
pub(crate) enum NewIdentity {
    Verified(VerifiedIdentity),
    Refused(IdentityRefusal),
}

/// Why no account can be made for a person: the reason to show, the text for the log, and the email of the
/// existing account for [`OidcRefusal::EmailTaken`].
pub(crate) struct IdentityRefusal {
    pub reason: OidcRefusal,
    pub log: &'static str,
    pub login: Option<String>,
}

impl OidcRefusal {
    /// The `sign_in_error` the sign-in page is sent with.
    pub fn code(self) -> &'static str {
        match self {
            Self::EmailTaken => "email_taken",
            Self::EmailUnverified => "email_unverified",
            Self::ProviderRefused => "provider_refused",
            Self::SignInExpired => "sign_in_expired",
            Self::ProviderUnreachable => "provider_unreachable",
            Self::AccountDeactivated => "account_deactivated",
            Self::AccountTurnedOff => "account_turned_off",
        }
    }
}

/// Where a refused sign-in goes: the sign-in page, told why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcRefused {
    pub reason: OidcRefusal,
    /// The page the sign-in started from, so a refusal there keeps it.
    pub redirect: Option<String>,
    /// The email of the existing account, for [`OidcRefusal::EmailTaken`].
    pub login: Option<String>,
}

/// How a sign-in starts.
#[derive(Debug)]
pub enum OidcStart {
    /// Send the browser to the provider, and set the sign-in cookie to `cookie`.
    Authorize {
        authorize_url: String,
        cookie: String,
    },
    Refused(OidcRefused),
}

/// What the provider's redirect to the callback carried.
#[derive(Debug)]
pub struct OidcCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

/// How a sign-in ends at the callback. In each case but [`OidcCallback::NeedsUsername`] the sign-in cookie ends.
#[derive(Debug)]
pub enum OidcCallback {
    /// A known identity: a session, and the page to go to.
    SignedIn {
        grant: SessionGrant,
        redirect: Option<String>,
    },
    /// A new person: the username step. The sign-in cookie is kept for it.
    NeedsUsername,
    Refused(OidcRefused),
}

/// What the username step shows of the person.
#[derive(Debug)]
pub struct OidcPending {
    pub display_name: DisplayName,
    pub email: Email,
}

/// A user made by the username step.
#[derive(Debug)]
pub struct OidcRegistered {
    pub grant: SessionGrant,
    pub redirect: Option<String>,
}

type DiscoveryFailure = openidconnect::DiscoveryError<openidconnect::HttpClientError<reqwest::Error>>;
type ProviderClient =
    CoreClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointMaybeSet, EndpointMaybeSet>;

impl Services {
    /// The provider's label, or [`ServiceError::NotFound`] when the server has none.
    pub fn oidc_label(&self) -> Result<String, ServiceError> {
        Ok(self.oidc()?.label.clone())
    }

    /// `BASE_URL` without a trailing slash, which the pages a sign-in sends the browser to are under.
    pub fn oidc_app_url(&self) -> Result<String, ServiceError> {
        Ok(self.oidc()?.app_url.clone())
    }

    fn oidc(&self) -> Result<&OidcSettings, ServiceError> {
        self.settings.oidc.as_ref().ok_or(ServiceError::NotFound)
    }

    /// Starts a sign-in: stores nothing, and says where to send the browser and what the cookie holds. `redirect` is
    /// kept only if it is an app path ([`is_app_path`]). A provider that can't be reached refuses the sign-in.
    pub async fn start_oidc_sign_in(&self, redirect: Option<&str>) -> Result<OidcStart, ServiceError> {
        let oidc = self.oidc()?;
        let redirect = redirect.filter(|path| is_app_path(path));
        let now = self.now();
        let client = match discover(oidc, now, false).await {
            Ok(client) => client,
            Err(error) => {
                // The fetch logged the failure, once.
                tracing::debug!(kind = error.kind, "provider sign-in not started: no discovery");
                return Ok(OidcStart::Refused(OidcRefused {
                    reason: OidcRefusal::ProviderUnreachable,
                    redirect: redirect.map(str::to_owned),
                    login: None,
                }));
            }
        };

        let state = random_token();
        let nonce = random_token();
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let ends_at =
            pending_sign_in_ends_at(now).ok_or(ServiceError::Invalid(domain::ValidationError::TimestampOutOfRange))?;
        let cookie = SignInCookie {
            state: state.clone(),
            nonce: nonce.clone(),
            verifier: verifier.secret().clone(),
            redirect: redirect.map(str::to_owned),
            ends_at: ends_at.as_millis(),
        };

        let (csrf, nonce_value) = (CsrfToken::new(state), Nonce::new(nonce));
        let (authorize_url, _, _) = client
            .authorize_url(
                AuthenticationFlow::<CoreResponseType>::AuthorizationCode,
                move || csrf,
                move || nonce_value,
            )
            .add_scopes(oidc.scopes.iter().cloned().map(Scope::new))
            .set_pkce_challenge(challenge)
            .url();
        tracing::info!("provider sign-in started");
        Ok(OidcStart::Authorize {
            authorize_url: authorize_url.to_string(),
            cookie: cookie.encode(),
        })
    }

    /// Ends a sign-in at the callback. `cookie` is the sign-in cookie of the browser, whose `state` must be the one
    /// the provider sent back, and which must not have ended.
    ///
    /// Every refusal makes nothing and is logged with its reason. A known identity gets a session, as after a
    /// password, and its name and email aren't refreshed from the provider; a new one is kept on a row for
    /// [`Services::register_oidc_user`], and only if its email is verified and no account has it.
    pub async fn finish_oidc_sign_in(
        &self,
        cookie: Option<&str>,
        query: OidcCallbackQuery,
    ) -> Result<OidcCallback, ServiceError> {
        let oidc = self.oidc()?;
        let now = self.now();
        let decoded = cookie.and_then(SignInCookie::decode);
        // The cookie is the browser's to edit, so the path is checked again.
        let redirect = decoded
            .as_ref()
            .and_then(|cookie| cookie.redirect.as_deref())
            .filter(|path| is_app_path(path))
            .map(str::to_owned);
        let refuse = |reason: OidcRefusal, log: &str, login: Option<String>| {
            tracing::info!(reason = reason.code(), "provider sign-in refused: {log}");
            Ok::<_, ServiceError>(OidcCallback::Refused(OidcRefused {
                reason,
                redirect: redirect.clone(),
                login,
            }))
        };

        let current = match (&decoded, query.state.as_deref()) {
            (Some(cookie), Some(state)) if cookie.state == state && cookie.ends_at > now.as_millis() => cookie,
            _ => return refuse(OidcRefusal::SignInExpired, "no live sign-in for this browser", None),
        };
        let Some(code) = query.code.filter(|_| query.error.is_none()) else {
            return refuse(
                OidcRefusal::ProviderRefused,
                "the provider sent an error or no code",
                None,
            );
        };

        // Groups matter only when a team is mapped to them.
        let groups_claim = (!self.settings.group_teams.is_empty()).then_some(oidc.groups_claim());
        let claims = match verify_code(oidc, groups_claim, code, current, now).await {
            Ok(claims) => claims,
            Err(failure) => return refuse(failure.reason(), failure.log(), None),
        };
        // Kept only when signing out reaches the provider.
        let id_token_to_keep = oidc.provider_logout.then(|| claims.id_token.clone());
        if let Some(Groups::Unknown(reason)) = &claims.groups {
            tracing::warn!(
                claim = oidc.groups_claim(),
                reason,
                "provider sign-in has no usable groups; team memberships kept"
            );
        }
        let mut moved_from = None;
        let mut known = store::identities::find_identity_user(&self.db, oidc.issuer(), &claims.subject).await?;
        if known.is_none()
            && let Some(previous) = &claims.previous_subject
        {
            // An identity made before the claim was configured is still keyed on the token's `sub`.
            known = store::identities::find_identity_user(&self.db, oidc.issuer(), previous).await?;
            if known.is_some() {
                moved_from = Some(previous.as_str());
            }
        }
        if let Some(user_id) = known {
            let user = store::users::find_user(&self.db, user_id)
                .await?
                .ok_or_else(|| StoreError::corrupt("user_identities", &claims.subject, "no such user"))?;
            let personal_team = self.load_personal_team(&self.db, &user).await?;
            let txn = self.db.begin().await.map_err(StoreError::from)?;
            // The provider's pushes decide the teams they have pushed, instead of the token's groups. The teams are
            // locked before they are read, as a push does.
            self.lock_group_teams(&txn).await?;
            if let Some(previous) = moved_from {
                // As in `register_oidc_user`: a subject newly linked to an account must not race a SCIM write to the
                // records that carry it, so a deactivation already pushed applies at this sign-in.
                store::scim::lock_users_by_external_id(&txn, &claims.subject).await?;
                store::scim::lock_external_id(&txn, &claims.subject).await?;
                store::identities::move_identity(&txn, oidc.issuer(), previous, &claims.subject).await?;
            }
            // A deactivation holds this lock until it has ended the person's sign-ins, so the session opened below
            // either comes after it and is refused, or before it and is ended by it.
            store::teams::lock_team(&txn, personal_team).await?;
            self.sync_sign_in_groups(&txn, user.id, &claims.subject, claims.groups.clone(), now)
                .await?;
            let grant = match self.open_session(&txn, user, now, id_token_to_keep.as_deref()).await {
                Err(ServiceError::AccountDeactivated) => {
                    if moved_from.is_some() {
                        // The move is kept: rolling it back would leave the identity out of reach of SCIM, and the
                        // person's sessions and tokens valid. What a push does to a linked inactive person is done
                        // here; their teams were already synced from the pushed state above.
                        self.apply_scim_state_to_moved(&txn, &claims.subject, now).await?;
                        txn.commit().await.map_err(StoreError::from)?;
                    } else {
                        // Nothing of this sign-in is kept, not even the groups it brought.
                        txn.rollback().await.map_err(StoreError::from)?;
                    }
                    return refuse(
                        OidcRefusal::AccountDeactivated,
                        "the provider deactivated the account",
                        None,
                    );
                }
                Err(ServiceError::AccountTurnedOff) => {
                    if moved_from.is_some() {
                        // The move is kept, as above; SCIM's state for it isn't applied here.
                        txn.commit().await.map_err(StoreError::from)?;
                    } else {
                        txn.rollback().await.map_err(StoreError::from)?;
                    }
                    return refuse(
                        OidcRefusal::AccountTurnedOff,
                        "an operator turned the account off",
                        None,
                    );
                }
                opened => opened?,
            };
            txn.commit().await.map_err(StoreError::from)?;
            self.delete_expired_sessions().await;
            tracing::info!(user_id = %grant.user.id, "user signed in through the provider");
            return Ok(OidcCallback::SignedIn { grant, redirect });
        }

        let identity = match self.new_identity(claims, id_token_to_keep).await? {
            NewIdentity::Verified(identity) => identity,
            NewIdentity::Refused(IdentityRefusal { reason, log, login }) => return refuse(reason, log, login),
        };
        let ends_at =
            pending_sign_in_ends_at(now).ok_or(ServiceError::Invalid(domain::ValidationError::TimestampOutOfRange))?;
        let state_hash = sha256_hex(&current.state);
        // A second code for the same state, from the person going back, replaces the row.
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        store::oidc_sign_ins::delete_oidc_sign_in(&txn, &state_hash).await?;
        store::oidc_sign_ins::insert_oidc_sign_in(
            &txn,
            &NewOidcSignIn {
                state_hash: &state_hash,
                nonce: &current.nonce,
                pkce_verifier: &current.verifier,
                redirect: redirect.as_deref(),
                identity: &identity,
                now,
                expires_at: ends_at,
            },
        )
        .await?;
        txn.commit().await.map_err(StoreError::from)?;
        if let Err(error) = store::oidc_sign_ins::delete_ended_oidc_sign_ins(&self.db, now, HOUSEKEEPING_BATCH).await {
            tracing::warn!(?error, "can't delete ended provider sign-ins");
        }
        tracing::info!("provider sign-in verified, waiting for a username");
        Ok(OidcCallback::NeedsUsername)
    }

    /// What a person with no account needs to get one: a verified email no account has, and a display name. The
    /// first check that fails is the refusal.
    pub(crate) async fn new_identity(
        &self,
        claims: IdentityClaims,
        id_token: Option<String>,
    ) -> Result<NewIdentity, ServiceError> {
        let refused = |reason, log, login| Ok(NewIdentity::Refused(IdentityRefusal { reason, log, login }));
        let Some(email) = claims.verified_email() else {
            return refused(OidcRefusal::EmailUnverified, "no verified email", None);
        };
        if store::users::find_user_by_email(&self.db, &email).await?.is_some() {
            return refused(
                OidcRefusal::EmailTaken,
                "an account has this email",
                Some(email.as_str().to_owned()),
            );
        }
        let Some(display_name) = choose_display_name(claims.name.as_deref(), email.as_str()) else {
            return refused(OidcRefusal::ProviderRefused, "no usable display name", None);
        };
        Ok(NewIdentity::Verified(VerifiedIdentity {
            subject: claims.subject,
            email,
            display_name,
            groups: match claims.groups {
                Some(Groups::Known(groups)) => Some(groups.into_iter().collect()),
                Some(Groups::Unknown(_)) | None => None,
            },
            id_token,
        }))
    }

    /// The name and email the username step shows. [`ServiceError::NotFound`] when there is no provider, no such
    /// sign-in, it isn't verified yet, or it ended.
    pub async fn load_oidc_pending(&self, cookie: &str) -> Result<OidcPending, ServiceError> {
        let cookie = SignInCookie::decode(cookie).ok_or(ServiceError::NotFound)?;
        let (_, verified) = self.find_verified_oidc_sign_in(&cookie).await?;
        Ok(OidcPending {
            display_name: verified.display_name,
            email: verified.email,
        })
    }

    /// Makes the user of a verified sign-in with the username they picked: the user, their personal team and first
    /// heap, the identity and a session, in one transaction, and ends the sign-in. Registration being closed doesn't
    /// matter. Fails like registering when the username or the email is taken, and leaves the sign-in for another
    /// try; [`ServiceError::NotFound`] when there is none to finish, so a second call after success finds nothing.
    pub async fn register_oidc_user(&self, cookie: &str, username: &str) -> Result<OidcRegistered, ServiceError> {
        let oidc = self.oidc()?;
        let cookie = SignInCookie::decode(cookie).ok_or(ServiceError::NotFound)?;
        let (row, verified) = self.find_verified_oidc_sign_in(&cookie).await?;
        let username = Handle::parse(username, Field::Username)?;
        let team_name = Name::parse(verified.display_name.as_str())?;

        let now = self.now();
        let txn = self.db.begin().await.map_err(StoreError::from)?;
        let made = self
            .insert_identity_user(&txn, oidc.issuer(), &verified, username, team_name, now)
            .await?;
        let grant = self
            .open_session(&txn, made.user, now, verified.id_token.as_deref())
            .await?;
        store::oidc_sign_ins::delete_oidc_sign_in(&txn, &sha256_hex(&cookie.state)).await?;
        txn.commit().await.map_err(StoreError::from)?;

        tracing::info!(user_id = %grant.user.id, team_id = %made.team.id, heap_id = %made.heap.id, "user registered through the provider");
        Ok(OidcRegistered {
            grant,
            redirect: row.redirect,
        })
    }

    /// In the caller's transaction, makes the user of `verified` with the username they picked: the locks, the user,
    /// their personal team and first heap, the identity under `issuer` and the sync of their groups. The caller then
    /// signs them in as its path does.
    pub(crate) async fn insert_identity_user(
        &self,
        txn: &impl ConnectionTrait,
        issuer: &str,
        verified: &VerifiedIdentity,
        username: Handle,
        team_name: Name,
        now: Timestamp,
    ) -> Result<PersonalUser, ServiceError> {
        self.lock_group_teams(txn).await?;
        // A SCIM write to the person's records finds no account until this commits, so it couldn't end the session
        // opened after it. Locking the records, and the subject for a record being created with it or moved onto it,
        // puts the two in turn: the session is refused after a deactivation, or ended by one that comes after it.
        store::scim::lock_users_by_external_id(txn, &verified.subject).await?;
        store::scim::lock_external_id(txn, &verified.subject).await?;
        let made = self
            .insert_personal_user(
                txn,
                verified.email.clone(),
                username,
                verified.display_name.clone(),
                team_name,
                now,
            )
            .await?;
        store::identities::insert_identity(txn, made.user.id, issuer, &verified.subject, now).await?;
        // The provider's pushes decide the teams they have pushed, instead of the token's groups. A sign-in that
        // didn't know the groups, or came before they were kept, changes no other membership.
        let token_groups = verified
            .groups
            .clone()
            .map(|groups| Groups::Known(groups.into_iter().collect()));
        self.sync_sign_in_groups(txn, made.user.id, &verified.subject, token_groups, now)
            .await?;
        Ok(made)
    }

    /// The sign-in the cookie's `state` names, when the provider has verified the person and it hasn't ended.
    async fn find_verified_oidc_sign_in(
        &self,
        cookie: &SignInCookie,
    ) -> Result<(OidcSignIn, VerifiedIdentity), ServiceError> {
        self.oidc()?;
        let row = store::oidc_sign_ins::find_oidc_sign_in(&self.db, &sha256_hex(&cookie.state))
            .await?
            .filter(|row| row.expires_at > self.now())
            .ok_or(ServiceError::NotFound)?;
        let verified = row.verified.clone().ok_or(ServiceError::NotFound)?;
        Ok((row, verified))
    }
}

/// What the provider sign-in's cookie holds from the start to the username step. It isn't signed: it goes back only
/// to the browser that started, and editing it only breaks that browser's sign-in.
#[derive(Serialize, Deserialize)]
struct SignInCookie {
    state: String,
    nonce: String,
    verifier: String,
    redirect: Option<String>,
    /// When the sign-in ends, in Unix milliseconds.
    ends_at: i64,
}

impl SignInCookie {
    fn encode(&self) -> String {
        // A struct of strings and a number always serializes.
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).unwrap_or_default())
    }

    /// `None` when `value` isn't a cookie this server made: bad base64, bad JSON or a missing field.
    fn decode(value: &str) -> Option<Self> {
        let bytes = URL_SAFE_NO_PAD.decode(value).ok()?;
        serde_json::from_slice(&bytes).ok()
    }
}

/// Fetches the provider's discovery document and keys, with the end session endpoint if it names one.
async fn discover_metadata(oidc: &OidcSettings) -> Result<ProviderMetadataWithLogout, DiscoveryFailure> {
    ProviderMetadataWithLogout::discover_async(oidc.issuer.clone(), &oidc.http).await
}

/// The provider's discovery document and keys: those kept while they are younger than [`DISCOVERY_LIFETIME`], else
/// fetched. With `refetch`, those kept are used only while they are younger than [`RETRY_AFTER`]. A fetch that failed
/// within [`RETRY_AFTER`] is answered again instead of a new fetch. A failed fetch leaves what was kept.
async fn provider_metadata(
    oidc: &OidcSettings,
    now: Timestamp,
    refetch: bool,
) -> Result<ProviderMetadataWithLogout, DiscoveryFailed> {
    let mut discovered = Arc::clone(&oidc.discovered).lock_owned().await;
    let keep_for = if refetch { RETRY_AFTER } else { DISCOVERY_LIFETIME };
    if let Some((metadata, fetched_at)) = &discovered.fetched
        && now.since(*fetched_at) < keep_for
    {
        return Ok(metadata.clone());
    }
    if let Some((failed, failed_at)) = discovered.failed
        && now.since(failed_at) < RETRY_AFTER
    {
        return Err(failed);
    }
    // The fetch runs in its own task, holding the lock, so a request that goes away mid-fetch can't cancel it: its
    // outcome is always kept, and the next request doesn't fetch again.
    let oidc = oidc.clone();
    let fetch = tokio::spawn(
        async move {
            let fetched = discover_metadata(&oidc).await.map_err(|error| DiscoveryFailed {
                kind: discovery_kind(&error),
                unreachable: matches!(error, openidconnect::DiscoveryError::Request(_)),
            });
            match &fetched {
                Ok(metadata) => {
                    discovered.fetched = Some((metadata.clone(), now));
                    discovered.failed = None;
                }
                Err(failed) => {
                    tracing::warn!(kind = failed.kind, "provider discovery failed");
                    discovered.failed = Some((*failed, now));
                }
            }
            fetched
        }
        .in_current_span(),
    );
    fetch.await.unwrap_or_else(|error| {
        tracing::error!(panicked = error.is_panic(), "provider discovery fetch stopped");
        Err(DiscoveryFailed {
            kind: "the fetch stopped",
            unreachable: true,
        })
    })
}

/// The client for the provider's discovery document and keys, as [`provider_metadata`] gives them.
async fn discover(oidc: &OidcSettings, now: Timestamp, refetch: bool) -> Result<ProviderClient, DiscoveryFailed> {
    let metadata = provider_metadata(oidc, now, refetch).await?;
    Ok(
        CoreClient::from_provider_metadata(metadata, oidc.client_id.clone(), Some(oidc.client_secret.clone()))
            .set_redirect_uri(oidc.redirect_uri.clone()),
    )
}

/// The URL that ends the person's session at the provider and sends them back to `/login`, or `None` when the
/// provider names no end session endpoint, can't be reached, or `id_token` isn't a token. Signing out never fails
/// because of the provider, so a failure is only logged, without the token.
pub(crate) async fn provider_logout_url(oidc: &OidcSettings, id_token: &str) -> Option<String> {
    let metadata = match discover_metadata(oidc).await {
        Ok(metadata) => metadata,
        Err(error) => {
            tracing::warn!(
                kind = discovery_kind(&error),
                "provider logout skipped: discovery failed"
            );
            return None;
        }
    };
    let end_session_endpoint = metadata.additional_metadata().end_session_endpoint.clone()?;
    let id_token = CoreIdToken::from_str(id_token).ok()?;
    let post_logout_redirect_uri = PostLogoutRedirectUrl::new(format!("{}/login", oidc.app_url)).ok()?;
    let url = LogoutRequest::from(end_session_endpoint)
        .set_id_token_hint(&id_token)
        .set_client_id(oidc.client_id.clone())
        .set_post_logout_redirect_uri(post_logout_redirect_uri)
        .http_get_url();
    Some(url.to_string())
}

pub(crate) fn discovery_kind(error: &DiscoveryFailure) -> &'static str {
    match error {
        openidconnect::DiscoveryError::Request(_) => "request failed",
        openidconnect::DiscoveryError::Response(..) => "bad status",
        openidconnect::DiscoveryError::Parse(_) => "unparsable document",
        openidconnect::DiscoveryError::Validation(_) => "invalid document",
        // `DiscoveryError` is non-exhaustive.
        _ => "other",
    }
}

/// What the ID token said, once checked.
#[derive(Clone, Debug)]
pub struct IdentityClaims {
    /// The value of the configured subject claim.
    pub subject: String,
    /// The token's `sub`, under which an identity made before the setting may still be keyed. `None` when it is the
    /// subject.
    pub previous_subject: Option<String>,
    pub email: Option<String>,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    /// The ID token as the provider sent it, which was verified.
    pub id_token: String,
    /// `None` when the groups weren't asked for.
    pub groups: Option<Groups>,
    /// When the token was issued (`iat`), in milliseconds since the Unix epoch.
    pub issued_at: i64,
}

impl IdentityClaims {
    /// What the ID token `compact` says, once its signature and claims were checked into `claims`: the subject from
    /// the claim `subject_claim`, and the groups from `groups_claim` when it is given. `None` when the subject claim
    /// isn't a non-empty string.
    pub(crate) fn read(
        claims: &CoreIdTokenClaims,
        compact: String,
        subject_claim: &str,
        groups_claim: Option<&str>,
    ) -> Option<Self> {
        // The signature was checked, so the payload can be read as it is.
        let subject = token_payload(&compact).and_then(|payload| match payload.get(subject_claim) {
            Some(Value::String(subject)) if !subject.is_empty() => Some(subject.clone()),
            _ => None,
        })?;
        let sub = claims.subject().as_str();
        Some(Self {
            previous_subject: (sub != subject).then(|| sub.to_owned()),
            subject,
            email: claims.email().map(|email| email.as_str().to_owned()),
            email_verified: claims.email_verified(),
            name: claims
                .name()
                .and_then(|name| name.get(None))
                .map(|name| name.as_str().trim().to_owned()),
            groups: groups_claim.map(|claim| read_groups(&compact, claim)),
            issued_at: claims.issue_time().timestamp_millis(),
            id_token: compact,
        })
    }

    /// The email, only when the provider says it is verified and it is an address.
    pub(crate) fn verified_email(&self) -> Option<Email> {
        self.email
            .as_deref()
            .filter(|_| self.email_verified == Some(true))
            .and_then(|email| Email::parse(email).ok())
    }
}

/// Why a code couldn't be turned into checked claims.
enum VerifyFailure {
    Unreachable(&'static str),
    Refused(&'static str),
}

impl VerifyFailure {
    fn reason(&self) -> OidcRefusal {
        match self {
            Self::Unreachable(_) => OidcRefusal::ProviderUnreachable,
            Self::Refused(_) => OidcRefusal::ProviderRefused,
        }
    }

    fn log(&self) -> &'static str {
        match self {
            Self::Unreachable(what) | Self::Refused(what) => what,
        }
    }
}

/// Exchanges the code with the sign-in's verifier, and checks the ID token's signature, issuer, audience, expiry and
/// the sign-in's nonce. A network failure is told apart from a provider that answered no.
/// The subject is read from the claim `oidc.subject_claim()`, and the groups from `groups_claim` when it is given.
/// An ID token signed by a key we don't have is checked once more against keys fetched again, as `now` allows.
async fn verify_code(
    oidc: &OidcSettings,
    groups_claim: Option<&str>,
    code: String,
    sign_in: &SignInCookie,
    now: Timestamp,
) -> Result<IdentityClaims, VerifyFailure> {
    let client = verify_discover(oidc, now, false).await?;
    let request = client
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|_| VerifyFailure::Refused("no token endpoint"))?
        .set_pkce_verifier(PkceCodeVerifier::new(sign_in.verifier.clone()));
    let response = request.request_async(&oidc.http).await.map_err(|error| match error {
        openidconnect::RequestTokenError::Request(_) => VerifyFailure::Unreachable("token request failed"),
        openidconnect::RequestTokenError::ServerResponse(_) => VerifyFailure::Refused("token request refused"),
        openidconnect::RequestTokenError::Parse(..) => VerifyFailure::Refused("unparsable token response"),
        openidconnect::RequestTokenError::Other(_) => VerifyFailure::Refused("token request failed"),
    })?;
    let id_token = response.id_token().ok_or(VerifyFailure::Refused("no ID token"))?;
    let nonce = Nonce::new(sign_in.nonce.clone());
    let refetched;
    let claims = match id_token.claims(&client.id_token_verifier(), &nonce) {
        Err(ClaimsVerificationError::SignatureVerification(SignatureVerificationError::NoMatchingKey)) => {
            refetched = verify_discover(oidc, now, true).await?;
            id_token.claims(&refetched.id_token_verifier(), &nonce)
        }
        checked => checked,
    }
    .map_err(|_| VerifyFailure::Refused("ID token not valid"))?;
    IdentityClaims::read(claims, id_token.to_string(), oidc.subject_claim(), groups_claim)
        .ok_or(VerifyFailure::Refused("the ID token has no usable subject claim"))
}

/// [`discover`], with a network failure told apart from a provider that answered no.
async fn verify_discover(oidc: &OidcSettings, now: Timestamp, refetch: bool) -> Result<ProviderClient, VerifyFailure> {
    discover(oidc, now, refetch).await.map_err(|failed| {
        if failed.unreachable {
            VerifyFailure::Unreachable(failed.kind)
        } else {
            VerifyFailure::Refused(failed.kind)
        }
    })
}
