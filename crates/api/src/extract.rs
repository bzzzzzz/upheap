//! Request extractors and middleware: session cookie, bearer token, CSRF header, timezone, `If-Match`, and
//! body/query/path wrappers whose rejections are problem responses.

use axum::extract::MatchedPath;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::HeaderValue;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use domain::oauth::DeviceName;
use domain::personal_token::PERSONAL_TOKEN_PREFIX;
use domain::run::{RunError, RunForbidden};
use domain::validation::Field;
use domain::{RunId, ValidationError, Version};
use jiff::tz::TimeZone;
use service::Principal;
use service::ServiceError;
use service::auth::SessionToken;
use service::oauth::OAuthSecret;
use service::proxy_auth::{Audience, ProxyAuth};
use utoipa::IntoParams;

use crate::CookieSettings;
use crate::{ApiError, AppState};

/// The session cookie's name over plain HTTP.
pub(crate) const SESSION_COOKIE: &str = "heap_session";
/// The session cookie's name when cookies are `Secure`. A browser takes a `__Host-` cookie only from this host, with
/// `Path=/` and no `Domain`, so a sibling subdomain can't plant one that signs the person in to another account.
const SECURE_SESSION_COOKIE: &str = "__Host-heap_session";
pub(crate) const CSRF_HEADER: &str = "x-csrf-protection";
pub(crate) const TIME_ZONE_HEADER: &str = "time-zone";
/// The run an agent writes in, set by the CLI when `UPHEAP_RUN` is.
pub(crate) const RUN_HEADER: &str = "upheap-run";
/// The run whose review an agent writes in, set by the CLI when `UPHEAP_REVIEW` is.
pub(crate) const REVIEW_HEADER: &str = "upheap-review";

/// The agent a request names, with the rules of a device name: trimmed, and blank is none. One that no claim would
/// accept is `422 invalid_fields` on `agent`.
pub(crate) fn agent_name(raw: Option<&str>) -> Result<Option<DeviceName>, ServiceError> {
    raw.map(DeviceName::parse)
        .transpose()
        .map(Option::flatten)
        .map_err(|_| ServiceError::Invalid(ValidationError::FieldInvalid { field: Field::Agent }))
}

/// What a request made in a run (with the `Upheap-Run` header) may do besides read: the one place that says which
/// writes an agent has (architecture.md, Data model, Runs). A request is allowed when its method and route template
/// are listed here, and the service then checks the run and the item, and for the item's `PATCH`, which fields. Every
/// other write is refused with `run_forbidden`: replying to a question, sending and taking back, retrying, claiming
/// another run, heaps, teams, tags, parameters and views belong to the person. A run adds a task or a note, with a
/// context, to any heap the person can edit; one it makes from its own item (a split) may start blocked by another
/// it made. It closes its own item as became once something was made from it, or makes it a step of a task of the heap.
/// It makes a heap from its own item, with a context, and never edits a heap after. It publishes documents and versions
/// of them, uploads their images, and comments on and replies in their threads, on its own item. It asks for the
/// person's new comments on its item.
///
/// Templates are those the routes are registered with, under `/api/v1`.
const RUN_ALLOWED_WRITES: &[(Method, &str)] = &[
    (Method::POST, "/teams/{team}/heaps"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/became"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/to-step"),
    (Method::PATCH, "/teams/{team}/heaps/{heap}/items/{item}"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/steps"),
    (Method::PATCH, "/teams/{team}/heaps/{heap}/items/{item}/steps/{step}"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/questions"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/comments"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/documents"),
    (Method::POST, "/teams/{team}/heaps/{heap}/items/{item}/images"),
    (
        Method::POST,
        "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments",
    ),
    (
        Method::POST,
        "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments/{comment}/replies",
    ),
    (
        Method::POST,
        "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/versions",
    ),
    (Method::POST, "/work/runs/{run}/heartbeat"),
    (Method::POST, "/work/runs/{run}/new-comments"),
    (Method::POST, "/work/runs/{run}/reached"),
    (Method::POST, "/work/runs/{run}/hand-back"),
    (Method::POST, "/work/runs/{run}/watch"),
    (Method::POST, "/work/runs/{run}/finish"),
];

/// What a request made in a review (with the `Upheap-Review` header) may do besides read. The list is the one write:
/// a review exists to add items linked to the run that ended, and finishing it is the loop's own call, made without
/// the header. Anything more would let a pass that runs after the agent's run ended act in that run's name beyond
/// what it needs (architecture.md, Data model, Runs). The service checks the run and the grant.
const REVIEW_ALLOWED_WRITES: &[(Method, &str)] = &[(Method::POST, "/teams/{team}/heaps/{heap}/items")];

/// The run ID the header `name` holds, when the request has it. One that isn't a run ID is `400`.
fn run_id_header(parts: &Parts, header: &str, name: &str) -> Result<Option<RunId>, ApiError> {
    let Some(value) = parts.headers.get(header) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .and_then(|raw| uuid::Uuid::parse_str(raw.trim()).ok())
        .map(|id| Some(RunId::from_uuid(id)))
        .ok_or_else(|| ApiError::BadRequest {
            code: "invalid_header",
            detail: format!("{name} must be a run ID"),
        })
}

/// Whether the request's method and route template are in `allowed`.
fn is_listed(parts: &Parts, allowed: &[(Method, &str)]) -> bool {
    let route = parts
        .extensions
        .get::<MatchedPath>()
        .map(|matched| matched.as_str())
        .map(|path| path.strip_prefix("/api/v1").unwrap_or(path));
    route.is_some_and(|route| {
        allowed
            .iter()
            .any(|(method, template)| *method == parts.method && *template == route)
    })
}

/// `principal` made in the run `Upheap-Run` names or the review `Upheap-Review` names, when the request has the
/// header. A header that isn't a run ID is `400`, on a read as on a write. A read in a run or a review is just a
/// read; a write must be one the header allows ([`RUN_ALLOWED_WRITES`], [`REVIEW_ALLOWED_WRITES`]), and with both
/// headers one both allow.
fn in_run(parts: &Parts, principal: Principal) -> Result<Principal, ApiError> {
    let run = run_id_header(parts, RUN_HEADER, "Upheap-Run")?;
    let review = run_id_header(parts, REVIEW_HEADER, "Upheap-Review")?;
    if matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return Ok(principal);
    }
    let refused = (run.is_some() && !is_listed(parts, RUN_ALLOWED_WRITES))
        || (review.is_some() && !is_listed(parts, REVIEW_ALLOWED_WRITES));
    if refused {
        return Err(ApiError::Service(RunError::Forbidden(RunForbidden::Person).into()));
    }
    Ok(Principal {
        run,
        review,
        ..principal
    })
}

/// JSON body; a malformed body is a `400` problem.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(ApiError))]
pub(crate) struct ApiJson<T>(pub T);

/// Query string; a malformed query is a `400` problem.
#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(ApiError))]
pub(crate) struct ApiQuery<T>(pub T);

/// Path parameters; a malformed ID is a `404` problem.
#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub(crate) struct ApiPath<T>(pub T);

/// The caller, from a bearer token, the sign-on proxy's header or the session cookie. Records `user_id` on the request
/// span. Behind a sign-on proxy the proxy's header, or the command-line client's, is the only credential besides a bearer
/// token, and the cookie is never read.
///
/// A request whose `Authorization` header uses the `Bearer` scheme is authenticated by it alone, and any cookie is
/// ignored, even when the token is malformed or empty. That is what lets such requests skip the CSRF check
/// ([`require_csrf_header`]): a forged cross-site request can carry the victim's cookie but can't set this header, so
/// it either has no bearer header and needs the CSRF one, or has one and gets nothing from the cookie. Other schemes,
/// such as the `Basic` credentials a browser sends to a proxy with `auth_basic`, are ignored: the browser adds those
/// to cross-site requests too, so they prove nothing, and the cookie and the CSRF check apply as usual.
pub(crate) struct CurrentUser(pub Principal);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let principal = if has_bearer_scheme(&parts.headers) {
            let token = bearer_token(&parts.headers).ok_or(ApiError::BearerRejected)?;
            let authenticated = if token.expose().starts_with(PERSONAL_TOKEN_PREFIX) {
                // An OAuth token is random too and may begin the same way, so one that is no personal token's is
                // tried as that.
                match state.services.authenticate_personal_token(&token).await {
                    Err(ServiceError::Unauthenticated) => state.services.authenticate_access_token(&token).await,
                    other => other,
                }
            } else {
                state.services.authenticate_access_token(&token).await
            };
            authenticated.map_err(|err| match err {
                ServiceError::Unauthenticated => ApiError::BearerRejected,
                other => ApiError::Service(other),
            })?
        } else if let Some(proxy) = state.services.proxy_auth() {
            proxy_principal(parts, state, proxy).await?
        } else {
            session_principal(parts, state).await?
        };
        tracing::Span::current().record("user_id", tracing::field::display(principal.user_id));
        let principal = in_run(parts, principal)?;
        Ok(Self(principal))
    }
}

/// The caller from the session cookie alone, for what only the user in their browser may do: approving a client's
/// access. A request with a bearer token is refused, so a client holding a token can't approve more access for
/// itself, and so the request can't have skipped the CSRF check. Behind a sign-on proxy it is the proxy's header
/// that signs the person in, in its own header alone and only for the proxy's audience, never the command-line
/// client's, and the cookie is never read: the session is then `None`.
pub(crate) struct SessionUser(pub Principal, pub Option<SessionToken>);

impl FromRequestParts<AppState> for SessionUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        if has_bearer_scheme(&parts.headers) {
            return Err(ServiceError::Unauthenticated.into());
        }
        let (principal, session) = match state.services.proxy_auth() {
            Some(proxy) => {
                let token = proxy.own_token(&parts.headers).ok_or(ApiError::ProxyAuthMissing)?;
                (state.services.authenticate_proxy(token, Audience::Proxy).await?, None)
            }
            None => (
                session_principal(parts, state).await?,
                session_token(&parts.headers, &state.cookies),
            ),
        };
        tracing::Span::current().record("user_id", tracing::field::display(principal.user_id));
        Ok(Self(principal, session))
    }
}

/// The caller if there is one, for what anyone holding a link may do and a signed-in caller gets more from: opening
/// an invite link. Records `user_id` on the request span when there is a caller.
///
/// A bearer token is authenticated exactly as for [`CurrentUser`], and a rejected one is `401`: a client that sends
/// one expects it to count. Otherwise a session cookie is used, and one that is unknown or expired counts as signed
/// out, not as `401`, because the page behind the link works signed out too and the person can't act on the error.
/// Behind a sign-on proxy the header signs the person in instead, and its errors are passed on: an unknown subject
/// gets `proxy_account_needed`, which sends the web app to the username step.
pub(crate) struct MaybeUser(pub Option<Principal>);

impl FromRequestParts<AppState> for MaybeUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let principal = if has_bearer_scheme(&parts.headers) {
            let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
            Some(principal)
        } else if let Some(proxy) = state.services.proxy_auth() {
            Some(proxy_principal(parts, state, proxy).await?)
        } else {
            match session_principal(parts, state).await {
                Ok(principal) => Some(principal),
                Err(ApiError::Service(ServiceError::Unauthenticated)) => None,
                Err(other) => return Err(other),
            }
        };
        Ok(Self(principal))
    }
}

async fn session_principal(parts: &Parts, state: &AppState) -> Result<Principal, ApiError> {
    let token = session_token(&parts.headers, &state.cookies).ok_or(ServiceError::Unauthenticated)?;
    Ok(state.services.authenticate_session(&token).await?)
}

/// The caller the ID token in the proxy's header, or the command-line client's, signs in, each for its own audience.
/// Without either header, or with a value that isn't text, the request has no credential.
pub(crate) async fn proxy_principal(parts: &Parts, state: &AppState, proxy: &ProxyAuth) -> Result<Principal, ApiError> {
    let (token, audience) = proxy_token(&parts.headers, proxy)?;
    Ok(state.services.authenticate_proxy(token, audience).await?)
}

/// The ID token the sign-on proxy forwarded, or the command-line client sent, with the audience its header requires.
pub(crate) fn proxy_token<'a>(headers: &'a HeaderMap, proxy: &ProxyAuth) -> Result<(&'a str, Audience), ApiError> {
    proxy.token(headers).ok_or(ApiError::ProxyAuthMissing)
}

/// Whether the `Authorization` header uses the `Bearer` scheme (RFC 6750 §2.1), compared ignoring case, whatever
/// follows it. The one test of "is this a bearer request", for authentication and the CSRF check alike.
fn has_bearer_scheme(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(' ').next())
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
}

/// The token from an `Authorization: Bearer <token>` header, or nothing when the header doesn't hold one: another
/// scheme, or `Bearer` with no token or a malformed one.
fn bearer_token(headers: &HeaderMap) -> Option<OAuthSecret> {
    if !has_bearer_scheme(headers) {
        return None;
    }
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (_, token) = value.split_once(' ')?;
    let token = token.trim();
    let valid = !token.is_empty() && !token.contains(' ');
    valid.then(|| OAuthSecret::from_client(token.to_owned()))
}

/// The session token from the `Cookie` header, if there is one. When cookies are `Secure`, only the `__Host-` cookie
/// counts: an unprefixed one could have been planted by a sibling subdomain.
pub(crate) fn session_token(headers: &HeaderMap, settings: &CookieSettings) -> Option<SessionToken> {
    let name = cookie_name(settings, SESSION_COOKIE, SECURE_SESSION_COOKIE);
    cookie_value(headers, name).map(SessionToken::from_client)
}

/// The value of the cookie called `name` in the `Cookie` headers, if there is one.
fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(cookie, _)| *cookie == name)
        .map(|(_, value)| value.to_owned())
}

/// The name a cookie goes by under `settings`: with the `__Host-` prefix when it is `Secure`.
fn cookie_name(settings: &CookieSettings, plain: &'static str, secure: &'static str) -> &'static str {
    if settings.secure { secure } else { plain }
}

/// A `Set-Cookie` value for the cookie `name`, at `Path=/` as the `__Host-` prefix needs.
fn set_cookie(name: &str, value: &str, max_age: u64, settings: &CookieSettings) -> Option<HeaderValue> {
    let secure = if settings.secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!(
        "{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    ))
    .ok()
}

/// A `Set-Cookie` value that stores `token` as the session cookie.
pub(crate) fn session_cookie(token: &SessionToken, settings: &CookieSettings) -> Option<HeaderValue> {
    let name = cookie_name(settings, SESSION_COOKIE, SECURE_SESSION_COOKIE);
    set_cookie(name, token.expose(), settings.max_age.as_secs(), settings)
}

/// The `Set-Cookie` value that removes the session cookie.
pub(crate) fn clear_session_cookie(settings: &CookieSettings) -> HeaderValue {
    if settings.secure {
        HeaderValue::from_static("__Host-heap_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure")
    } else {
        HeaderValue::from_static("heap_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    }
}

/// The `Time-Zone` request header, documented once.
#[derive(IntoParams)]
#[into_params(parameter_in = Header)]
#[allow(dead_code)] // Only read by utoipa to document the header; `ClientTimeZone` reads the value.
pub(crate) struct TimeZoneHeader {
    /// The device's IANA timezone, for example `Europe/Berlin`. Labels and dates use it. Defaults to UTC.
    #[param(rename = "Time-Zone")]
    time_zone: Option<String>,
}

/// The client's IANA timezone from the `Time-Zone` header. UTC when the header is missing.
pub(crate) struct ClientTimeZone(pub TimeZone);

impl<S: Send + Sync> FromRequestParts<S> for ClientTimeZone {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let Some(value) = parts.headers.get(TIME_ZONE_HEADER) else {
            return Ok(Self(TimeZone::UTC));
        };
        let invalid = || ApiError::BadRequest {
            code: "invalid_time_zone",
            detail: "Time-Zone must be an IANA timezone name such as Europe/Berlin".to_owned(),
        };
        let name = value.to_str().map_err(|_| invalid())?;
        TimeZone::get(name).map(Self).map_err(|_| invalid())
    }
}

/// The expected version from `If-Match`, as `"3"` or `3`. Missing is a `428` problem.
pub(crate) struct IfMatch(pub Version);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let value = parts.headers.get(header::IF_MATCH).ok_or(ApiError::VersionRequired)?;
        let raw = value
            .to_str()
            .unwrap_or_default()
            .trim()
            .trim_start_matches("W/")
            .trim_matches('"');
        raw.parse::<u32>()
            .ok()
            .filter(|v| *v >= 1)
            .map(|v| Self(Version::new(v)))
            .ok_or(ApiError::BadRequest {
                code: "invalid_if_match",
                detail: "If-Match must hold the version being edited, for example \"3\"".to_owned(),
            })
    }
}

/// Refuses state-changing requests that lack the CSRF header.
///
/// Browsers only let same-origin scripts set custom headers (cross-origin ones need a CORS preflight, which
/// this server never approves), so the header proves the request came from the app. Together with
/// `SameSite=Lax` cookies this blocks cross-site request forgery, including on sign-in.
///
/// Requests with a bearer token don't need it: they are authenticated by the token and never by a cookie
/// ([`CurrentUser`]), and a cross-site page can't set that header either. CSRF is a cookie problem. Other
/// `Authorization` schemes don't exempt a request, as a browser may add them to cross-site requests itself, and
/// neither does a sign-on proxy's header, which a browser's proxy adds to forged requests too.
pub(crate) async fn require_csrf_header(request: Request, next: Next) -> Response {
    let safe = matches!(*request.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let exempt = safe || has_bearer_scheme(request.headers());
    if !exempt && !request.headers().contains_key(CSRF_HEADER) {
        return ApiError::CsrfHeaderMissing.into_response();
    }
    next.run(request).await
}

/// The provider sign-in's cookie over plain HTTP.
const OIDC_COOKIE: &str = "upheap_oidc";
/// The provider sign-in's cookie when cookies are `Secure`, prefixed as the session cookie is so a sibling subdomain
/// can't plant its own sign-in in this browser.
const SECURE_OIDC_COOKIE: &str = "__Host-upheap_oidc";

/// The sign-in cookie of the provider sign-in this browser started, from the `Cookie` header, if there is one. When
/// cookies are `Secure`, only the `__Host-` one counts.
pub(crate) fn oidc_state(headers: &HeaderMap, settings: &CookieSettings) -> Option<String> {
    cookie_value(headers, cookie_name(settings, OIDC_COOKIE, SECURE_OIDC_COOKIE))
}

/// A `Set-Cookie` value that keeps the sign-in `value` for the 15 minutes a sign-in through the provider lasts.
/// `Secure` when the session cookie is.
pub(crate) fn oidc_cookie(value: &str, settings: &CookieSettings) -> Option<HeaderValue> {
    let name = cookie_name(settings, OIDC_COOKIE, SECURE_OIDC_COOKIE);
    let max_age = domain::oidc::PENDING_SIGN_IN_LIFETIME.as_seconds_ceil();
    set_cookie(name, value, max_age.unsigned_abs(), settings)
}

/// A `Set-Cookie` value that removes the sign-in cookie.
pub(crate) fn clear_oidc_cookie(settings: &CookieSettings) -> HeaderValue {
    if settings.secure {
        HeaderValue::from_static("__Host-upheap_oidc=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure")
    } else {
        HeaderValue::from_static("upheap_oidc=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    }
}
