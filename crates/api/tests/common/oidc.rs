//! A fake OpenID Connect provider: an axum server on a free local port that serves discovery, the keys and a token
//! endpoint, and signs ID tokens with the fixed test key in `tests/fixtures`.
//!
//! The test reads `state`, `nonce` and `code_challenge` from the `Location` of the start, says which claims the
//! provider vouches for with [`FakeProvider::code_for`], and sends the code to the callback. The token endpoint
//! checks the PKCE verifier against the challenge, so a callback that exchanged a wrong one fails.
//!
//! It also plays the provider of a public native client such as the command-line one: [`parse_public_authorization`]
//! reads the client's own authorization URL, [`FakeProvider::code_for_public`] makes the code for it, and the token
//! endpoint then takes the client ID in the form, with no secret, issues refresh tokens, and refreshes and revokes
//! them. A public client may also sign in with the device flow: the device endpoint hands out codes, and after
//! [`FakeProvider::approve_devices`] the token endpoint turns each into tokens, after one `authorization_pending`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Form, Json, Router};
use openidconnect::core::{
    CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey,
};
use openidconnect::{
    AdditionalClaims, Audience, EndUserEmail, EndUserName, IdToken, IdTokenClaims, IssuerUrl, JsonWebKeyId,
    LocalizedClaim, Nonce, PrivateSigningKey, StandardClaims, SubjectIdentifier,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use service::oidc::OidcSettings;
use tokio::net::TcpListener;

pub const CLIENT_ID: &str = "upheap-test";
pub const CLIENT_SECRET: &str = "test-client-secret";
pub const LABEL: &str = "Acme SSO";
/// The public URL the tests give the server.
pub const APP_URL: &str = "https://upheap.example.test";

/// A test key, made for these tests only. It signs nothing real.
const TEST_SIGNING_KEY: &str = include_str!("../fixtures/oidc-test-signing-key.pem");
/// A second test key that the provider doesn't publish, to sign tokens that must be rejected.
const WRONG_SIGNING_KEY: &str = include_str!("../fixtures/oidc-test-wrong-signing-key.pem");
const KEY_ID: &str = "test-key";
/// The ID of the key the provider moves to with [`FakeProvider::rotate_key`].
const ROTATED_KEY_ID: &str = "rotated-key";
/// The nonce of a token signed with [`FakeProvider::id_token`]: real proxy tokens carry one.
const PROXY_NONCE: &str = "proxy-nonce";

/// Claims the ID token carries besides the standard ones, whatever their names.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ExtraClaims {
    #[serde(flatten)]
    claims: serde_json::Map<String, Value>,
}

impl AdditionalClaims for ExtraClaims {}

type TestIdToken = IdToken<ExtraClaims, CoreGenderClaim, CoreJweContentEncryptionAlgorithm, CoreJwsSigningAlgorithm>;

/// What the provider vouches for with one code.
#[derive(Clone, Debug)]
pub struct Claims {
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: Option<bool>,
    pub name: Option<String>,
    /// Further claims in the ID token, such as the groups.
    pub extra: serde_json::Map<String, Value>,
    /// What is wrong with the ID token, if anything. A valid token by default.
    pub fault: TokenFault,
}

/// How the fake provider spoils an ID token, to show the server rejects it.
#[derive(Clone, Debug, Default)]
pub struct TokenFault {
    /// Instead of the nonce the start sent.
    pub nonce: Option<String>,
    /// Instead of the client ID.
    pub audience: Option<String>,
    /// Instead of the issuer.
    pub issuer: Option<String>,
    /// Instead of one hour from now (a negative one is already past).
    pub expires_in: Option<chrono::Duration>,
    /// Sign with the key the provider doesn't publish.
    pub wrong_key: bool,
    /// Issued this long before now, instead of now.
    pub issued_before: Option<chrono::Duration>,
}

impl Claims {
    /// A person with a verified email address and a name.
    pub fn verified(subject: &str, email: &str, name: &str) -> Self {
        Self {
            subject: subject.to_owned(),
            email: Some(email.to_owned()),
            email_verified: Some(true),
            name: Some(name.to_owned()),
            extra: serde_json::Map::new(),
            fault: TokenFault::default(),
        }
    }

    /// The same claims with one more in the ID token.
    #[must_use]
    pub fn with_claim(mut self, name: &str, value: Value) -> Self {
        self.extra.insert(name.to_owned(), value);
        self
    }
}

/// What the start sent to the provider's authorization endpoint.
#[derive(Debug)]
pub struct AuthorizationRequest {
    pub state: String,
    pub nonce: String,
    pub code_challenge: String,
}

#[derive(Clone)]
struct Grant {
    claims: Claims,
    nonce: String,
    code_challenge: String,
    /// The client the ID token is for.
    client_id: String,
}

/// What a public client's authorization URL asked for.
#[derive(Debug)]
pub struct PublicAuthorization {
    pub client_id: String,
    pub redirect_uri: String,
    pub scope: String,
    pub state: String,
    pub code_challenge: String,
}

struct Shared {
    issuer: String,
    key: CoreRsaPrivateSigningKey,
    wrong_key: CoreRsaPrivateSigningKey,
    /// The key the provider publishes and signs with after [`FakeProvider::rotate_key`].
    rotated_key: CoreRsaPrivateSigningKey,
    rotated: AtomicBool,
    grants: Mutex<HashMap<String, Grant>>,
    /// Whether discovery names an end session endpoint. Off by default.
    end_session: AtomicBool,
    /// Whether discovery answers with an error.
    discovery_fails: AtomicBool,
    /// How many times the discovery document was asked for.
    discoveries: AtomicUsize,
    /// Whether discovery waits a second before it answers.
    discovery_slow: AtomicBool,
    /// The ID token the token endpoint answered with last.
    last_id_token: Mutex<Option<String>>,
    /// The refresh tokens a public client holds, with what to issue when it refreshes.
    refresh_tokens: Mutex<HashMap<String, Grant>>,
    /// How many tokens a public client was given, so each differs.
    issued: AtomicUsize,
    /// Whether a refresh is refused with `invalid_grant`.
    refresh_refused: AtomicBool,
    /// Whether a refresh is answered without an ID token.
    refresh_without_id_token: AtomicBool,
    /// Whether a refresh leaves the refresh token as it was, and answers without one.
    refresh_keeps_token: AtomicBool,
    /// The tokens the revocation endpoint was given, in order.
    revoked: Mutex<Vec<String>>,
    /// Whether discovery leaves out the device authorization endpoint.
    no_device_flow: AtomicBool,
    /// Whether discovery names the token and revocation endpoints on `localhost`, not `127.0.0.1`.
    endpoints_on_localhost: AtomicBool,
    /// The device codes handed out, with the client that asked and whether it has been polled yet.
    devices: Mutex<HashMap<String, (String, bool)>>,
    /// What the device codes are approved as, if they are.
    approved_devices: Mutex<Option<Claims>>,
}

impl Shared {
    /// The key the provider publishes and signs with.
    fn active_key(&self) -> &CoreRsaPrivateSigningKey {
        if self.rotated.load(Ordering::SeqCst) {
            &self.rotated_key
        } else {
            &self.key
        }
    }
}

#[derive(Clone)]
pub struct FakeProvider {
    /// With a trailing slash and a path, to show that the issuer is used exactly as configured.
    pub issuer: String,
    shared: Arc<Shared>,
}

impl FakeProvider {
    pub async fn start() -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let issuer = format!("http://{}/realm/", listener.local_addr()?);
        let key = CoreRsaPrivateSigningKey::from_pem(TEST_SIGNING_KEY, Some(JsonWebKeyId::new(KEY_ID.to_owned())))
            .map_err(anyhow::Error::msg)?;
        let wrong_key =
            CoreRsaPrivateSigningKey::from_pem(WRONG_SIGNING_KEY, Some(JsonWebKeyId::new(KEY_ID.to_owned())))
                .map_err(anyhow::Error::msg)?;
        let rotated_key =
            CoreRsaPrivateSigningKey::from_pem(WRONG_SIGNING_KEY, Some(JsonWebKeyId::new(ROTATED_KEY_ID.to_owned())))
                .map_err(anyhow::Error::msg)?;
        let shared = Arc::new(Shared {
            issuer: issuer.clone(),
            key,
            wrong_key,
            rotated_key,
            rotated: AtomicBool::new(false),
            grants: Mutex::new(HashMap::new()),
            end_session: AtomicBool::new(false),
            discovery_fails: AtomicBool::new(false),
            discoveries: AtomicUsize::new(0),
            discovery_slow: AtomicBool::new(false),
            last_id_token: Mutex::new(None),
            refresh_tokens: Mutex::new(HashMap::new()),
            issued: AtomicUsize::new(0),
            refresh_refused: AtomicBool::new(false),
            refresh_without_id_token: AtomicBool::new(false),
            refresh_keeps_token: AtomicBool::new(false),
            revoked: Mutex::new(Vec::new()),
            no_device_flow: AtomicBool::new(false),
            endpoints_on_localhost: AtomicBool::new(false),
            devices: Mutex::new(HashMap::new()),
            approved_devices: Mutex::new(None),
        });
        let router = Router::new()
            .route("/realm/.well-known/openid-configuration", get(discovery))
            .route("/realm/keys", get(keys))
            .route("/realm/token", post(token))
            .route("/realm/revoke", post(revoke))
            .route("/realm/device", post(device))
            .with_state(shared.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self { issuer, shared })
    }

    /// The server's settings for this provider.
    pub fn settings(&self) -> Result<OidcSettings> {
        settings_for(&self.issuer)
    }

    /// Makes discovery name an end session endpoint, which is [`FakeProvider::end_session_endpoint`].
    pub fn support_logout(&self) {
        self.shared.end_session.store(true, Ordering::SeqCst);
    }

    /// Makes discovery answer with an error from now on, as a provider that is down does.
    pub fn fail_discovery(&self) {
        self.shared.discovery_fails.store(true, Ordering::SeqCst);
    }

    /// Makes discovery wait a second before it answers from now on, as a provider that is slow does.
    pub fn slow_discovery(&self) {
        self.shared.discovery_slow.store(true, Ordering::SeqCst);
    }

    /// How many times the discovery document was asked for.
    pub fn discoveries(&self) -> usize {
        self.shared.discoveries.load(Ordering::SeqCst)
    }

    /// From now on the provider publishes and signs with a second key, under the key ID `rotated-key`.
    pub fn rotate_key(&self) {
        self.shared.rotated.store(true, Ordering::SeqCst);
    }

    /// An ID token for `claims`, signed directly as a proxy in front of the provider would forward it, with a fixed
    /// nonce.
    pub fn id_token(&self, claims: Claims) -> Result<String> {
        let grant = Grant {
            claims,
            nonce: PROXY_NONCE.to_owned(),
            code_challenge: String::new(),
            client_id: CLIENT_ID.to_owned(),
        };
        id_token(&self.shared, &grant).context("can't sign the ID token")
    }

    pub fn end_session_endpoint(&self) -> String {
        format!("{}logout", self.issuer)
    }

    /// The ID token the token endpoint issued last.
    pub fn last_id_token(&self) -> Result<String> {
        self.shared
            .last_id_token
            .lock()
            .ok()
            .and_then(|token| token.clone())
            .context("no ID token issued")
    }

    /// A code that the token endpoint turns into an ID token with `claims`, for the sign-in `request` started.
    pub fn code_for(&self, request: &AuthorizationRequest, claims: Claims) -> String {
        let code = format!("code-{}", request.state);
        let grant = Grant {
            claims,
            nonce: request.nonce.clone(),
            code_challenge: request.code_challenge.clone(),
            client_id: CLIENT_ID.to_owned(),
        };
        if let Ok(mut grants) = self.shared.grants.lock() {
            grants.insert(code.clone(), grant);
        }
        code
    }

    /// [`FakeProvider::code_for`] for a public client's sign-in: the ID token is for the client the request names, and
    /// carries no nonce.
    pub fn code_for_public(&self, request: &PublicAuthorization, claims: Claims) -> String {
        let code = format!("code-{}", request.state);
        let grant = Grant {
            claims,
            nonce: String::new(),
            code_challenge: request.code_challenge.clone(),
            client_id: request.client_id.clone(),
        };
        if let Ok(mut grants) = self.shared.grants.lock() {
            grants.insert(code.clone(), grant);
        }
        code
    }

    /// Makes every refresh fail with `invalid_grant` from now on, as a provider that ended the session does.
    pub fn refuse_refresh(&self) {
        self.shared.refresh_refused.store(true, Ordering::SeqCst);
    }

    /// Makes every refresh answer without an ID token from now on.
    pub fn refresh_without_id_token(&self) {
        self.shared.refresh_without_id_token.store(true, Ordering::SeqCst);
    }

    /// Makes every refresh from now on leave the refresh token good and answer without a new one, as providers that
    /// don't rotate refresh tokens do.
    pub fn keep_refresh_tokens(&self) {
        self.shared.refresh_keeps_token.store(true, Ordering::SeqCst);
    }

    /// Makes discovery leave out the device authorization endpoint, as a provider without the device flow does.
    pub fn no_device_flow(&self) {
        self.shared.no_device_flow.store(true, Ordering::SeqCst);
    }

    /// Makes discovery name the token and revocation endpoints on `localhost`, a host other than the issuer's, on the
    /// same port.
    pub fn endpoints_on_localhost(&self) {
        self.shared.endpoints_on_localhost.store(true, Ordering::SeqCst);
    }

    /// Approves every device code, as `claims`: the token endpoint answers `authorization_pending` to the first poll
    /// of each, then issues tokens. Until then it only answers `authorization_pending`.
    pub fn approve_devices(&self, claims: Claims) {
        if let Ok(mut approved) = self.shared.approved_devices.lock() {
            *approved = Some(claims);
        }
    }

    /// The tokens the revocation endpoint was given, oldest first.
    pub fn revoked(&self) -> Vec<String> {
        self.shared
            .revoked
            .lock()
            .map(|revoked| revoked.clone())
            .unwrap_or_default()
    }
}

/// The server's settings for a provider at `issuer`.
pub fn settings_for(issuer: &str) -> Result<OidcSettings> {
    OidcSettings::new(issuer, CLIENT_ID, CLIENT_SECRET, LABEL, "openid email profile", APP_URL).context("oidc settings")
}

/// Reads what a public client's authorization URL asked for. Nothing in it is fixed but `response_type=code` and the
/// S256 challenge.
pub fn parse_public_authorization(url: &str) -> Result<PublicAuthorization> {
    let query: HashMap<String, String> = form_urlencoded::parse(url.split_once('?').context("no query")?.1.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let get = |name: &str| query.get(name).cloned().with_context(|| format!("no {name}"));
    anyhow::ensure!(get("response_type")? == "code", "not a code flow");
    anyhow::ensure!(get("code_challenge_method")? == "S256", "not S256");
    Ok(PublicAuthorization {
        client_id: get("client_id")?,
        redirect_uri: get("redirect_uri")?,
        scope: get("scope")?,
        state: get("state")?,
        code_challenge: get("code_challenge")?,
    })
}

/// Reads what the start sent from the `Location` it answered.
pub fn parse_authorization(location: &str) -> Result<AuthorizationRequest> {
    let url = location.split_once('?').context("no query")?.1;
    let query: HashMap<String, String> = form_urlencoded::parse(url.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let get = |name: &str| query.get(name).cloned().with_context(|| format!("no {name}"));
    anyhow::ensure!(get("response_type")? == "code", "not a code flow");
    anyhow::ensure!(get("client_id")? == CLIENT_ID, "wrong client");
    anyhow::ensure!(
        get("redirect_uri")? == format!("{APP_URL}/api/v1/auth/oidc/callback"),
        "wrong redirect URI"
    );
    anyhow::ensure!(get("code_challenge_method")? == "S256", "not S256");
    let scopes = get("scope")?;
    anyhow::ensure!(
        scopes.split(' ').any(|s| s == "openid") && scopes.contains("email"),
        "scopes {scopes}"
    );
    Ok(AuthorizationRequest {
        state: get("state")?,
        nonce: get("nonce")?,
        code_challenge: get("code_challenge")?,
    })
}

async fn discovery(State(shared): State<Arc<Shared>>) -> axum::response::Response {
    shared.discoveries.fetch_add(1, Ordering::SeqCst);
    if shared.discovery_slow.load(Ordering::SeqCst) {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    if shared.discovery_fails.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let issuer = &shared.issuer;
    let other = if shared.endpoints_on_localhost.load(Ordering::SeqCst) {
        issuer.replacen("127.0.0.1", "localhost", 1)
    } else {
        issuer.clone()
    };
    let mut document = json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}authorize"),
        "token_endpoint": format!("{other}token"),
        "revocation_endpoint": format!("{other}revoke"),
        "jwks_uri": format!("{issuer}keys"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
    });
    if !shared.no_device_flow.load(Ordering::SeqCst) {
        document["device_authorization_endpoint"] = json!(format!("{issuer}device"));
    }
    if shared.end_session.load(Ordering::SeqCst) {
        document["end_session_endpoint"] = json!(format!("{issuer}logout"));
    }
    Json(document).into_response()
}

async fn keys(State(shared): State<Arc<Shared>>) -> Json<Value> {
    let key = shared.active_key().as_verification_key();
    Json(json!({ "keys": [key] }))
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: String,
    code: Option<String>,
    code_verifier: Option<String>,
    client_id: Option<String>,
    refresh_token: Option<String>,
    device_code: Option<String>,
}

#[derive(Deserialize)]
struct DeviceRequest {
    client_id: String,
}

async fn device(State(shared): State<Arc<Shared>>, Form(request): Form<DeviceRequest>) -> Json<Value> {
    let mut n = 1;
    let mut device_code = "device-1".to_owned();
    if let Ok(mut devices) = shared.devices.lock() {
        n = devices.len() + 1;
        device_code = format!("device-{n}");
        devices.insert(device_code.clone(), (request.client_id, false));
    }
    Json(json!({
        "device_code": device_code,
        "user_code": format!("CODE-{n}"),
        "verification_uri": format!("{}activate", shared.issuer),
        "interval": 1,
    }))
}

/// The answer to a poll of a device code.
fn device_poll(shared: &Shared, request: &TokenRequest) -> axum::response::Response {
    let pending = || {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "authorization_pending" })),
        )
            .into_response()
    };
    let Some(code) = request.device_code.as_deref() else {
        return invalid_grant();
    };
    let client_id = {
        let Ok(mut devices) = shared.devices.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let Some((client_id, polled)) = devices.get_mut(code) else {
            return invalid_grant();
        };
        if !std::mem::replace(polled, true) {
            return pending();
        }
        client_id.clone()
    };
    let approved = shared.approved_devices.lock().ok().and_then(|claims| claims.clone());
    let Some(claims) = approved else {
        return pending();
    };
    let grant = Grant {
        claims,
        nonce: String::new(),
        code_challenge: String::new(),
        client_id,
    };
    let Some(id_token) = id_token(shared, &grant) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Ok(mut last) = shared.last_id_token.lock() {
        *last = Some(id_token.clone());
    }
    issue_public(shared, grant, Some(id_token))
}

async fn token(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    Form(request): Form<TokenRequest>,
) -> axum::response::Response {
    if request.grant_type == "refresh_token" {
        return refresh(&shared, &request);
    }
    if request.grant_type == "urn:ietf:params:oauth:grant-type:device_code" {
        return device_poll(&shared, &request);
    }
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("Basic "));
    let grant = request
        .code
        .as_ref()
        .and_then(|code| shared.grants.lock().ok().and_then(|mut grants| grants.remove(code)));
    // The server is a confidential client, with Basic credentials; the command-line client is a public one, which
    // says who it is in the form.
    let public = grant
        .as_ref()
        .is_some_and(|grant| request.client_id.as_deref() == Some(grant.client_id.as_str()))
        && request.client_id.as_deref() != Some(CLIENT_ID);
    let (Some(grant), true, "authorization_code", Some(verifier)) = (
        grant,
        basic || public,
        request.grant_type.as_str(),
        request.code_verifier.as_deref(),
    ) else {
        return invalid_grant();
    };
    if s256(verifier) != grant.code_challenge {
        return invalid_grant();
    }
    let Some(id_token) = id_token(&shared, &grant) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if let Ok(mut last) = shared.last_id_token.lock() {
        *last = Some(id_token.clone());
    }
    if public {
        return issue_public(&shared, grant, Some(id_token));
    }
    Json(json!({
        "access_token": "access-token",
        "token_type": "Bearer",
        "id_token": id_token,
    }))
    .into_response()
}

/// The answer to a public client: new tokens, and a refresh token that [`refresh`] takes.
fn issue_public(shared: &Shared, grant: Grant, id_token: Option<String>) -> axum::response::Response {
    let n = shared.issued.fetch_add(1, Ordering::SeqCst) + 1;
    let refresh_token = format!("refresh-{n}");
    let mut answer = json!({
        "access_token": format!("access-{n}"),
        "token_type": "Bearer",
        "refresh_token": refresh_token,
        "expires_in": 3600,
    });
    if let Some(id_token) = id_token {
        answer["id_token"] = json!(id_token);
    }
    if let Ok(mut tokens) = shared.refresh_tokens.lock() {
        tokens.insert(refresh_token, grant);
    }
    Json(answer).into_response()
}

fn refresh(shared: &Shared, request: &TokenRequest) -> axum::response::Response {
    let keeps = shared.refresh_keeps_token.load(Ordering::SeqCst);
    let held = request.refresh_token.as_ref().and_then(|token| {
        shared.refresh_tokens.lock().ok().and_then(|mut tokens| {
            if keeps {
                tokens.get(token).cloned()
            } else {
                tokens.remove(token)
            }
        })
    });
    let refused = shared.refresh_refused.load(Ordering::SeqCst);
    let Some(grant) = held.filter(|grant| !refused && request.client_id.as_deref() == Some(grant.client_id.as_str()))
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant", "error_description": "Token is not active" })),
        )
            .into_response();
    };
    let id_token = if shared.refresh_without_id_token.load(Ordering::SeqCst) {
        None
    } else {
        id_token(shared, &grant)
    };
    if let (Some(id_token), Ok(mut last)) = (&id_token, shared.last_id_token.lock()) {
        *last = Some(id_token.clone());
    }
    if keeps {
        let n = shared.issued.fetch_add(1, Ordering::SeqCst) + 1;
        let mut answer = json!({ "access_token": format!("access-{n}"), "token_type": "Bearer", "expires_in": 3600 });
        if let Some(id_token) = id_token {
            answer["id_token"] = json!(id_token);
        }
        return Json(answer).into_response();
    }
    issue_public(shared, grant, id_token)
}

#[derive(Deserialize)]
struct RevokeRequest {
    token: String,
    client_id: String,
}

async fn revoke(State(shared): State<Arc<Shared>>, Form(request): Form<RevokeRequest>) -> StatusCode {
    if request.client_id.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    if let Ok(mut tokens) = shared.refresh_tokens.lock() {
        tokens.remove(&request.token);
    }
    if let Ok(mut revoked) = shared.revoked.lock() {
        revoked.push(request.token);
    }
    StatusCode::OK
}

fn invalid_grant() -> axum::response::Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": "invalid_grant" }))).into_response()
}

/// The PKCE S256 challenge of `verifier`.
fn s256(verifier: &str) -> String {
    use openidconnect::PkceCodeChallenge;
    PkceCodeChallenge::from_code_verifier_sha256(&openidconnect::PkceCodeVerifier::new(verifier.to_owned()))
        .as_str()
        .to_owned()
}

/// Signed with real time: openidconnect checks the token's times against the system clock, not the server's.
fn id_token(shared: &Shared, grant: &Grant) -> Option<String> {
    let now = chrono::Utc::now();
    let mut standard = StandardClaims::new(SubjectIdentifier::new(grant.claims.subject.clone()));
    if let Some(email) = &grant.claims.email {
        standard = standard.set_email(Some(EndUserEmail::new(email.clone())));
    }
    standard = standard.set_email_verified(grant.claims.email_verified);
    if let Some(name) = &grant.claims.name {
        standard = standard.set_name(Some(LocalizedClaim::from(EndUserName::new(name.clone()))));
    }
    let fault = &grant.claims.fault;
    let issuer = fault.issuer.as_ref().unwrap_or(&shared.issuer);
    let audience = fault.audience.as_deref().unwrap_or(&grant.client_id);
    let expires_in = fault.expires_in.unwrap_or(chrono::Duration::hours(1));
    let nonce = fault.nonce.as_ref().unwrap_or(&grant.nonce);
    // Issued before it expired, even when it has.
    let issued_at = now.min(now + expires_in - chrono::Duration::minutes(1)) - fault.issued_before.unwrap_or_default();
    let claims = IdTokenClaims::<ExtraClaims, CoreGenderClaim>::new(
        IssuerUrl::new(issuer.clone()).ok()?,
        vec![Audience::new(audience.to_owned())],
        now + expires_in,
        issued_at,
        standard,
        ExtraClaims {
            claims: grant.claims.extra.clone(),
        },
    )
    .set_nonce((!nonce.is_empty()).then(|| Nonce::new(nonce.clone())));
    let key = if fault.wrong_key {
        &shared.wrong_key
    } else {
        shared.active_key()
    };
    TestIdToken::new(claims, key, CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256, None, None)
        .ok()
        .map(|token| token.to_string())
}

/// The value of the `__Host-upheap_oidc` cookie the response headers set, when it isn't the one that clears it.
pub fn oidc_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|value| value.strip_prefix("__Host-upheap_oidc="))
        .and_then(|rest| rest.split(';').next())
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}
