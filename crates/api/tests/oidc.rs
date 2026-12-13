//! Signing in through an OpenID Connect provider, against a fake one: the start, the callback, the username step,
//! and every way a sign-in is refused.

mod common;

use std::collections::HashMap;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode, header};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::oidc::{self, APP_URL, AuthorizationRequest, Claims, FakeProvider, LABEL, TokenFault};
use common::{CSRF, TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::{Value, json};
use service::operators::Operator;

const EMAIL: &str = "sam@example.test";

struct Harness {
    provider: FakeProvider,
    /// The server with the provider and registration closed.
    app: TestApp,
    /// The same server with no provider.
    plain: TestApp,
}

async fn harness() -> Result<Harness> {
    let provider = FakeProvider::start().await?;
    let plain = TestApp::start().await?;
    let app = plain.with_oidc(provider.settings()?);
    Ok(Harness { provider, app, plain })
}

/// A harness whose web sessions last `session_ttl`.
async fn harness_with_session_ttl(session_ttl: Duration) -> Result<Harness> {
    let provider = FakeProvider::start().await?;
    let plain = TestApp::start().await?;
    let app = plain.with_oidc_and_session_ttl(provider.settings()?, session_ttl);
    Ok(Harness { provider, app, plain })
}

/// A harness whose server signs out at the provider too, and whose provider names an end session endpoint when
/// `supported`.
async fn logout_harness(supported: bool) -> Result<Harness> {
    let provider = FakeProvider::start().await?;
    if supported {
        provider.support_logout();
    }
    let plain = TestApp::start().await?;
    let app = plain.with_oidc(provider.settings()?.with_provider_logout(true));
    Ok(Harness { provider, app, plain })
}

async fn sign_out(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::POST, "/api/v1/auth/logout", Some(session), None).await
}

/// A known person's sign-in, after a first one made them. Returns the session of the second.
async fn sign_in_as_sam(h: &Harness) -> Result<String> {
    sign_up(h, None, "sam").await?;
    let started = begin(&h.app, None).await?;
    let answered = finish(h, &started, sam()).await?;
    answered.session_cookie.context("no session cookie")
}

fn assert_signed_out_without_provider(response: &TestResponse) {
    expect_that!(response.status, eq(StatusCode::NO_CONTENT));
    expect_that!(response.body, eq(&Value::Null));
    expect_that!(
        set_cookies(response, "__Host-heap_session"),
        elements_are![contains_substring("Max-Age=0")]
    );
}

/// The query of the provider logout URL the answer carries, after checking it goes to the end session endpoint.
fn logout_query(h: &Harness, response: &TestResponse) -> Result<HashMap<String, String>> {
    expect_that!(response.status, eq(StatusCode::OK), "{}", response.body);
    expect_that!(
        set_cookies(response, "__Host-heap_session"),
        elements_are![contains_substring("Max-Age=0")]
    );
    let url = response.body["provider_logout_url"].as_str().context("no URL")?;
    let (endpoint, query) = url.split_once('?').context("no query")?;
    expect_that!(endpoint, eq(&h.provider.end_session_endpoint()));
    Ok(form_urlencoded::parse(query.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect())
}

fn expect_logout_query(h: &Harness, query: &HashMap<String, String>) -> Result<()> {
    expect_that!(query.get("id_token_hint"), some(eq(&h.provider.last_id_token()?)));
    expect_that!(query.get("client_id"), some(eq(oidc::CLIENT_ID)));
    expect_that!(
        query.get("post_logout_redirect_uri"),
        some(eq(&format!("{APP_URL}/login")))
    );
    Ok(())
}

/// A sign-in the start began.
struct Started {
    request: AuthorizationRequest,
    response: TestResponse,
    /// The value of the cookie the start set.
    cookie: String,
}

fn location(response: &TestResponse) -> Result<String> {
    Ok(response
        .headers
        .get(header::LOCATION)
        .context("no Location")?
        .to_str()?
        .to_owned())
}

/// The `Set-Cookie` values for `name`.
fn set_cookies(response: &TestResponse, name: &str) -> Vec<String> {
    response
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter(|value| value.starts_with(&format!("{name}=")))
        .map(str::to_owned)
        .collect()
}

fn encode(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

async fn start(app: &TestApp, redirect: Option<&str>) -> Result<TestResponse> {
    let path = match redirect {
        Some(redirect) => format!("/api/v1/auth/oidc/start?redirect={}", encode(redirect)),
        None => "/api/v1/auth/oidc/start".to_owned(),
    };
    app.send_with(Method::GET, &path, None, None, &[]).await
}

async fn begin(app: &TestApp, redirect: Option<&str>) -> Result<Started> {
    let response = start(app, redirect).await?;
    assert_eq!(response.status, StatusCode::SEE_OTHER, "{}", response.body);
    let request = oidc::parse_authorization(&location(&response)?)?;
    let cookie = oidc::oidc_cookie(&response.headers).context("no sign-in cookie")?;
    Ok(Started {
        request,
        response,
        cookie,
    })
}

async fn callback(app: &TestApp, cookie: Option<&str>, query: &str) -> Result<TestResponse> {
    let cookie = cookie.map(|value| format!("__Host-upheap_oidc={value}"));
    let headers: Vec<(&str, &str)> = cookie.iter().map(|cookie| ("cookie", cookie.as_str())).collect();
    app.send_with(
        Method::GET,
        &format!("/api/v1/auth/oidc/callback?{query}"),
        None,
        None,
        &headers,
    )
    .await
}

/// The callback after the provider vouched for `claims` in the sign-in `started`.
async fn finish(h: &Harness, started: &Started, claims: Claims) -> Result<TestResponse> {
    let state = &started.request.state;
    let code = h.provider.code_for(&started.request, claims);
    callback(&h.app, Some(&started.cookie), &format!("code={code}&state={state}")).await
}

async fn pending(app: &TestApp, cookie: &str) -> Result<TestResponse> {
    app.send_with(
        Method::GET,
        "/api/v1/auth/oidc/pending",
        None,
        None,
        &[("cookie", &format!("__Host-upheap_oidc={cookie}"))],
    )
    .await
}

async fn register(app: &TestApp, cookie: &str, username: &str) -> Result<TestResponse> {
    app.send_with(
        Method::POST,
        "/api/v1/auth/oidc/register",
        None,
        Some(json!({ "username": username })),
        &[CSRF, ("cookie", &format!("__Host-upheap_oidc={cookie}"))],
    )
    .await
}

fn sam() -> Claims {
    Claims::verified("subject-sam", EMAIL, "Sam Doe")
}

/// A first sign-in as Sam, through the username step, as `username`. Returns the registered response.
async fn sign_up(h: &Harness, redirect: Option<&str>, username: &str) -> Result<TestResponse> {
    let started = begin(&h.app, redirect).await?;
    let callback = finish(h, &started, sam()).await?;
    assert_eq!(location(&callback)?, format!("{APP_URL}/login/provider"));
    let registered = register(&h.app, &started.cookie, username).await?;
    assert_eq!(registered.status, StatusCode::CREATED, "{}", registered.body);
    Ok(registered)
}

async fn me(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me", Some(session), None).await
}

fn can_change_password(me: &TestResponse) -> bool {
    me.body["allowed_actions"]
        .as_array()
        .is_some_and(|actions| actions.contains(&json!("change_password")))
}

fn refusal_location(code: &str) -> String {
    format!("{APP_URL}/login?sign_in_error={code}")
}

#[gtest]
#[tokio::test]
async fn a_server_without_a_provider_has_no_sign_in_through_one() -> Result<()> {
    let app = TestApp::start().await?;
    let info = app.send(Method::GET, "/api/v1/auth/oidc", None, None).await?;
    expect_that!(info.status, eq(StatusCode::NOT_FOUND));
    expect_that!(start(&app, None).await?.status, eq(StatusCode::NOT_FOUND));
    let callback = callback(&app, None, "code=x&state=y").await?;
    expect_that!(callback.status, eq(StatusCode::NOT_FOUND));

    let (session, _) = app.register("ada@example.test").await?;
    let me = me(&app, &session).await?;
    expect_that!(can_change_password(&me), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_new_person_picks_a_username_even_when_registration_is_closed() -> Result<()> {
    let h = harness().await?;
    let info = h.app.send(Method::GET, "/api/v1/auth/oidc", None, None).await?;
    expect_that!(
        info.body,
        eq(&json!({ "label": LABEL, "password_sign_in": true, "proxy": null }))
    );

    let started = begin(&h.app, None).await?;
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    let cookies = set_cookies(&started.response, "__Host-upheap_oidc");
    expect_that!(
        cookies,
        elements_are![eq(&format!(
            "__Host-upheap_oidc={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=900; Secure",
            started.cookie
        ))]
    );
    expect_that!(
        location(&started.response)?,
        starts_with(format!("{}authorize?", h.provider.issuer))
    );

    let answered = finish(&h, &started, sam()).await?;
    expect_that!(answered.status, eq(StatusCode::SEE_OTHER));
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/login/provider")));
    expect_that!(set_cookies(&answered, "__Host-upheap_oidc"), is_empty());
    expect_that!(answered.session_cookie, none());

    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(1));
    let shown = pending(&h.app, &started.cookie).await?;
    expect_that!(shown.body, eq(&json!({ "display_name": "Sam Doe", "email": EMAIL })));

    let registered = register(&h.app, &started.cookie, "sam").await?;
    expect_that!(registered.status, eq(StatusCode::CREATED));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    expect_that!(registered.body["redirect"], eq(&Value::Null));
    expect_that!(registered.body["user"]["email"], eq(&json!(EMAIL)));
    expect_that!(
        set_cookies(&registered, "__Host-upheap_oidc"),
        elements_are![contains_substring("Max-Age=0")]
    );
    let session = registered.session_cookie.context("no session cookie")?;
    let me = me(&h.app, &session).await?;
    expect_that!(me.status, eq(StatusCode::OK));
    expect_that!(me.body["teams"][0]["slug"], eq(&json!("sam")));
    expect_that!(me.body["teams"][0]["heaps"][0]["slug"], eq(&json!("personal")));
    expect_that!(can_change_password(&me), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_known_person_is_signed_in_and_their_details_are_left_as_they_are() -> Result<()> {
    let h = harness().await?;
    sign_up(&h, None, "sam").await?;
    let users = h.app.count_rows("users").await?;

    let started = begin(&h.app, None).await?;
    let changed = Claims::verified("subject-sam", "other@example.test", "Someone Else");
    let answered = finish(&h, &started, changed).await?;
    expect_that!(answered.status, eq(StatusCode::SEE_OTHER));
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/")));
    expect_that!(
        set_cookies(&answered, "__Host-upheap_oidc"),
        elements_are![contains_substring("Max-Age=0")]
    );
    let session = answered.session_cookie.context("no session cookie")?;
    let me = me(&h.app, &session).await?;
    expect_that!(me.body["user"]["email"], eq(&json!(EMAIL)));
    expect_that!(me.body["user"]["display_name"], eq(&json!("Sam Doe")));
    expect_that!(h.app.count_rows("users").await?, eq(users));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    Ok(())
}

/// The cookie of `started` with its `redirect` set to `redirect`, as a browser could edit it.
fn with_redirect(started: &Started, redirect: &str) -> Result<String> {
    let mut cookie: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(&started.cookie)?)?;
    cookie["redirect"] = json!(redirect);
    Ok(URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cookie)?))
}

#[gtest]
#[tokio::test]
async fn a_return_path_edited_in_the_cookie_to_another_site_is_dropped() -> Result<()> {
    let h = harness().await?;
    sign_up(&h, None, "sam").await?;

    for edited in ["//evil.example", "@evil.example"] {
        let started = begin(&h.app, Some("/invite/abc")).await?;
        let cookie = with_redirect(&started, edited)?;
        let state = &started.request.state;
        let code = h.provider.code_for(&started.request, sam());
        let signed_in = callback(&h.app, Some(&cookie), &format!("code={code}&state={state}")).await?;
        expect_that!(location(&signed_in)?, eq(&format!("{APP_URL}/")), "{edited}");

        let started = begin(&h.app, Some("/invite/abc")).await?;
        let cookie = with_redirect(&started, edited)?;
        let state = &started.request.state;
        let refused = callback(&h.app, Some(&cookie), &format!("error=access_denied&state={state}")).await?;
        expect_that!(
            location(&refused)?,
            eq(&refusal_location("provider_refused")),
            "{edited}"
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_sign_in_from_an_invite_page_comes_back_to_it_and_the_session_can_join() -> Result<()> {
    let h = harness().await?;
    let (ana, _) = h.plain.register_as("ana@example.test", "Ana").await?;
    let team = h
        .plain
        .send(
            Method::POST,
            "/api/v1/teams",
            Some(&ana),
            Some(json!({ "name": "Ops" })),
        )
        .await?;
    let team_url = h.plain.team_url(team.body["id"].as_str().context("team id")?).await?;
    let link = h
        .plain
        .send(Method::POST, &format!("{team_url}/invite-links"), Some(&ana), None)
        .await?;
    let token = link.body["token"].as_str().context("token")?;
    let invite_path = format!("/invite/{token}");

    let registered = sign_up(&h, Some(&invite_path), "sam").await?;
    expect_that!(registered.body["redirect"], eq(&json!(invite_path)));
    let session = registered.session_cookie.context("no session cookie")?;
    let joined = h
        .app
        .send(
            Method::POST,
            &format!("/api/v1/invites/{token}/join"),
            Some(&session),
            None,
        )
        .await?;
    expect_that!(joined.status, eq(StatusCode::CREATED), "{}", joined.body);
    let me = me(&h.app, &session).await?;
    expect_that!(me.body["teams"].as_array().map(Vec::len), some(eq(2)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_email_of_a_local_account_is_refused_and_nothing_is_made() -> Result<()> {
    let h = harness().await?;
    h.plain.register_as(EMAIL, "Local Sam").await?;
    let users = h.app.count_rows("users").await?;

    let started = begin(&h.app, Some("/invite/abc")).await?;
    let answered = finish(&h, &started, sam()).await?;
    expect_that!(answered.status, eq(StatusCode::SEE_OTHER));
    expect_that!(
        location(&answered)?,
        eq(&format!(
            "{}&redirect=%2Finvite%2Fabc&login=sam%40example.test",
            refusal_location("email_taken")
        ))
    );
    expect_that!(
        set_cookies(&answered, "__Host-upheap_oidc"),
        elements_are![contains_substring("Max-Age=0")]
    );
    expect_that!(h.app.count_rows("users").await?, eq(users));
    expect_that!(h.app.count_rows("user_identities").await?, eq(0));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unconfirmed_local_account_holds_the_address_until_an_operator_frees_it() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let h = harness().await?;
    let app = h.plain.with_mail_and_oidc(dir.path(), h.provider.settings()?)?;
    let h = Harness { app, ..h };
    let registered = h
        .app
        .send(
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({
                "email": EMAIL,
                "username": "squatter",
                "display_name": "Local Sam",
                "password": "a long test password",
            })),
        )
        .await?;
    expect_that!(registered.status, eq(StatusCode::ACCEPTED), "{}", registered.body);
    let squatter = h.app.services.find_account_by_login("squatter").await?;

    let started = begin(&h.app, None).await?;
    let refused = finish(&h, &started, sam()).await?;
    expect_that!(location(&refused)?, starts_with(refusal_location("email_taken")));

    h.app
        .services
        .free_account_address(Operator::Server, squatter.id)
        .await?;
    let started = begin(&h.app, None).await?;
    let answered = finish(&h, &started, sam()).await?;
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/login/provider")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_email_the_provider_doesnt_vouch_for_is_refused() -> Result<()> {
    let h = harness().await?;
    let unverified = Claims {
        email_verified: Some(false),
        ..sam()
    };
    let missing_flag = Claims {
        email_verified: None,
        ..sam()
    };
    let no_email = Claims {
        email: None,
        email_verified: None,
        ..sam()
    };
    for claims in [unverified, missing_flag, no_email] {
        let started = begin(&h.app, None).await?;
        let answered = finish(&h, &started, claims).await?;
        expect_that!(location(&answered)?, eq(&refusal_location("email_unverified")));
    }
    expect_that!(h.app.count_rows("user_identities").await?, eq(0));
    Ok(())
}

/// The harness of `h`, with the same database and provider, and identities keyed on the claim `oid`.
fn keyed_on_oid(h: Harness) -> Result<Harness> {
    let app = h.plain.with_oidc(h.provider.settings()?.with_subject_claim("oid"));
    Ok(Harness { app, ..h })
}

#[gtest]
#[tokio::test]
async fn with_another_subject_claim_a_person_is_known_by_it_and_not_by_their_sub() -> Result<()> {
    let h = keyed_on_oid(harness().await?)?;

    let started = begin(&h.app, None).await?;
    let first = finish(&h, &started, sam().with_claim("oid", json!("oid-sam"))).await?;
    expect_that!(location(&first)?, eq(&format!("{APP_URL}/login/provider")));
    let registered = register(&h.app, &started.cookie, "sam").await?;
    assert_eq!(registered.status, StatusCode::CREATED, "{}", registered.body);
    let first_session = registered.session_cookie.context("no session cookie")?;

    // Entra's `sub` differs per app, so the same person can come with another one.
    let started = begin(&h.app, None).await?;
    let other_sub = Claims::verified("another-sub", EMAIL, "Sam Doe").with_claim("oid", json!("oid-sam"));
    let second = finish(&h, &started, other_sub).await?;
    expect_that!(location(&second)?, eq(&format!("{APP_URL}/")));
    let second_session = second.session_cookie.context("no session cookie")?;

    expect_that!(
        me(&h.app, &second_session).await?.body["user"]["id"],
        eq(&me(&h.app, &first_session).await?.body["user"]["id"])
    );
    expect_that!(h.app.count_rows("users").await?, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_token_without_the_subject_claim_is_refused_and_nothing_is_made() -> Result<()> {
    let h = keyed_on_oid(harness().await?)?;

    let started = begin(&h.app, None).await?;
    let answered = finish(&h, &started, sam()).await?;

    expect_that!(location(&answered)?, eq(&refusal_location("provider_refused")));
    expect_that!(h.app.count_rows("users").await?, eq(0));
    expect_that!(h.app.count_rows("user_identities").await?, eq(0));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_identity_made_under_sub_moves_to_the_subject_claim_at_the_next_sign_in() -> Result<()> {
    let h = harness().await?;
    let registered = sign_up(&h, None, "sam").await?;
    let session = registered.session_cookie.context("no session cookie")?;
    let user_id = me(&h.app, &session).await?.body["user"]["id"].clone();

    let h = keyed_on_oid(h)?;
    let started = begin(&h.app, None).await?;
    let answered = finish(&h, &started, sam().with_claim("oid", json!("oid-sam"))).await?;

    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/")));
    let session = answered.session_cookie.context("no session cookie")?;
    expect_that!(me(&h.app, &session).await?.body["user"]["id"], eq(&user_id));
    expect_that!(h.app.count_rows("users").await?, eq(1));
    expect_that!(h.app.count_rows("user_identities").await?, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_sign_in_the_provider_refused_or_that_took_too_long_is_refused() -> Result<()> {
    let h = harness().await?;

    let started = begin(&h.app, None).await?;
    let state = &started.request.state;
    let denied = callback(
        &h.app,
        Some(&started.cookie),
        &format!("error=access_denied&state={state}"),
    )
    .await?;
    expect_that!(location(&denied)?, eq(&refusal_location("provider_refused")));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));

    let started = begin(&h.app, None).await?;
    let other = begin(&h.app, None).await?;
    let code = h.provider.code_for(&started.request, sam());
    let answered = callback(
        &h.app,
        Some("another-browser"),
        &format!("code={code}&state={}", started.request.state),
    )
    .await?;
    expect_that!(location(&answered)?, eq(&refusal_location("sign_in_expired")));
    let another_start = callback(
        &h.app,
        Some(&other.cookie),
        &format!("code={code}&state={}", started.request.state),
    )
    .await?;
    expect_that!(location(&another_start)?, eq(&refusal_location("sign_in_expired")));
    let no_cookie = callback(&h.app, None, &format!("code={code}&state={}", started.request.state)).await?;
    expect_that!(location(&no_cookie)?, eq(&refusal_location("sign_in_expired")));

    let started = begin(&h.app, None).await?;
    h.app.clock.advance(Duration::from_minutes(16));
    let late = finish(&h, &started, sam()).await?;
    expect_that!(location(&late)?, eq(&refusal_location("sign_in_expired")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_id_token_that_should_be_rejected_is_refused_and_nothing_is_made() -> Result<()> {
    let h = harness().await?;
    let faults = [
        (
            "wrong nonce",
            TokenFault {
                nonce: Some("another-nonce".to_owned()),
                ..TokenFault::default()
            },
        ),
        (
            "wrong audience",
            TokenFault {
                audience: Some("another-client".to_owned()),
                ..TokenFault::default()
            },
        ),
        (
            "wrong issuer",
            TokenFault {
                issuer: Some("https://another-issuer.example.test/".to_owned()),
                ..TokenFault::default()
            },
        ),
        (
            "expired",
            TokenFault {
                // Real time: openidconnect doesn't read the server's clock.
                expires_in: Some(chrono::Duration::hours(-1)),
                ..TokenFault::default()
            },
        ),
        (
            "bad signature",
            TokenFault {
                wrong_key: true,
                ..TokenFault::default()
            },
        ),
    ];
    for (name, fault) in faults {
        let started = begin(&h.app, None).await?;
        let answered = finish(&h, &started, Claims { fault, ..sam() }).await?;
        expect_that!(answered.status, eq(StatusCode::SEE_OTHER), "{name}");
        expect_that!(
            location(&answered)?,
            eq(&refusal_location("provider_refused")),
            "{name}"
        );
        expect_that!(
            answered.headers.get_all(header::SET_COOKIE).iter().count(),
            eq(1),
            "{name}: only the state cookie is ended"
        );
        expect_that!(h.app.count_rows("user_identities").await?, eq(0), "{name}");
        expect_that!(h.app.count_rows("users").await?, eq(0), "{name}");
        expect_that!(h.app.count_rows("sessions").await?, eq(0), "{name}");
        expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0), "{name}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_username_step_ends_sixteen_minutes_after_the_callback() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;
    let state = &started.cookie;
    expect_that!(pending(&h.app, state).await?.status, eq(StatusCode::OK));

    h.app.clock.advance(Duration::from_minutes(16));
    expect_that!(pending(&h.app, state).await?.status, eq(StatusCode::NOT_FOUND));
    let registered = register(&h.app, state, "sam").await?;
    expect_that!(registered.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn starts_write_no_row() -> Result<()> {
    let h = harness().await?;
    for _ in 0..3 {
        begin(&h.app, Some("/invite/abc")).await?;
    }
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn ended_rows_are_deleted_at_the_next_new_identitys_callback() -> Result<()> {
    let h = harness().await?;
    let first = begin(&h.app, None).await?;
    finish(&h, &first, sam()).await?;
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(1));

    h.app.clock.advance(Duration::from_minutes(16));
    let second = begin(&h.app, None).await?;
    let other = Claims::verified("subject-lee", "lee@example.test", "Lee Doe");
    let answered = finish(&h, &second, other).await?;
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/login/provider")));
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_sign_in_that_wasnt_verified_has_no_username_step() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    let state = &started.cookie;
    expect_that!(pending(&h.app, state).await?.status, eq(StatusCode::NOT_FOUND));
    expect_that!(register(&h.app, state, "sam").await?.status, eq(StatusCode::NOT_FOUND));
    let no_cookie = h.app.send(Method::GET, "/api/v1/auth/oidc/pending", None, None).await?;
    expect_that!(no_cookie.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_secure_server_reads_only_the_prefixed_sign_in_cookie() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;

    // Act
    let unprefixed = h
        .app
        .send_with(
            Method::GET,
            "/api/v1/auth/oidc/pending",
            None,
            None,
            &[("cookie", &format!("upheap_oidc={}", started.cookie))],
        )
        .await?;
    let prefixed = pending(&h.app, &started.cookie).await?;

    // Assert
    expect_that!(unprefixed.status, eq(StatusCode::NOT_FOUND));
    expect_that!(prefixed.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_cli_authorization_request_is_the_page_to_return_to() -> Result<()> {
    let h = harness().await?;
    let path = format!(
        "/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=af0ifjsldkj",
        common::CLI_CLIENT,
        encode(common::CLI_REDIRECT),
        common::PKCE_CHALLENGE
    );

    let registered = sign_up(&h, Some(&path), "sam").await?;
    expect_that!(registered.body["redirect"], eq(&json!(path)));

    let started = begin(&h.app, Some(&path)).await?;
    let answered = finish(&h, &started, sam()).await?;
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}{path}")));

    let started = begin(&h.app, Some("//evil.example")).await?;
    let answered = finish(&h, &started, sam()).await?;
    expect_that!(location(&answered)?, eq(&format!("{APP_URL}/")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_bad_username_is_refused_and_the_sign_in_waits_for_another() -> Result<()> {
    let h = harness().await?;
    h.plain.register("sam@other.test").await?;

    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;
    let state = &started.cookie;

    let empty = register(&h.app, state, "").await?;
    expect_that!(
        (empty.status, &empty.body["code"]),
        eq((StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid_handle")))
    );
    let invalid = register(&h.app, state, "Not Valid!").await?;
    expect_that!(
        (invalid.status, &invalid.body["code"]),
        eq((StatusCode::UNPROCESSABLE_ENTITY, &json!("invalid_handle")))
    );
    let taken = register(&h.app, state, "sam").await?;
    expect_that!(
        (taken.status, &taken.body["code"], &taken.body["field"]),
        eq((StatusCode::CONFLICT, &json!("handle_taken"), &json!("username")))
    );
    expect_that!(taken.body["hint"], eq(&json!("sam-2")));
    expect_that!(h.app.count_rows("user_identities").await?, eq(0));

    let made = register(&h.app, state, "sam-doe").await?;
    expect_that!(made.status, eq(StatusCode::CREATED));
    let again = register(&h.app, state, "sam-doe-2").await?;
    expect_that!(again.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn register_needs_the_csrf_header() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;
    let response = h
        .app
        .send_with(
            Method::POST,
            "/api/v1/auth/oidc/register",
            None,
            Some(json!({ "username": "sam" })),
            &[("cookie", &format!("__Host-upheap_oidc={}", started.cookie))],
        )
        .await?;
    expect_that!(response.status, eq(StatusCode::FORBIDDEN));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_person_from_the_provider_has_no_password_to_sign_in_with() -> Result<()> {
    let h = harness().await?;
    sign_up(&h, None, "sam").await?;
    for login in [EMAIL, "sam"] {
        let response = h
            .app
            .send(
                Method::POST,
                "/api/v1/auth/login",
                None,
                Some(json!({ "login": login, "password": "a long test password" })),
            )
            .await?;
        expect_that!(response.status, eq(StatusCode::UNAUTHORIZED));
        expect_that!(response.body["code"], eq(&json!("invalid_credentials")));
    }
    Ok(())
}

async fn password_sign_in(app: &TestApp, password: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "login": "sam", "password": password })),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn a_provider_account_that_kept_a_password_cant_sign_in_with_it() -> Result<()> {
    // Arrange: an account with a password, tied to the issuer, as one that got a password through a reset before
    // resets refused provider accounts.
    const ISSUER: &str = "https://issuer.example";
    let plain = TestApp::start().await?;
    let (session, _) = plain.register(EMAIL).await?;
    let me = plain.send(Method::GET, "/api/v1/me", Some(&session), None).await?;
    let id = me.body["user"]["id"].as_str().context("no id")?;
    plain.link_identity(id, ISSUER, "subject-1").await?;
    let with_issuer = plain.with_oidc(oidc::settings_for(ISSUER)?);
    let with_other_issuer = plain.with_oidc(oidc::settings_for("https://other.example")?);

    // Act
    let right = password_sign_in(&with_issuer, "a long test password").await?;
    let wrong = password_sign_in(&with_issuer, "not the password").await?;
    let other_issuer = password_sign_in(&with_other_issuer, "a long test password").await?;
    let no_provider = password_sign_in(&plain, "a long test password").await?;

    // Assert
    expect_that!(right.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(right.body, eq(&wrong.body));
    expect_that!(right.body["code"], eq(&json!("invalid_credentials")));
    expect_that!(right.session_cookie, none());
    expect_that!(other_issuer.status, eq(StatusCode::OK));
    expect_that!(no_provider.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_operator_ends_a_provider_accounts_sign_ins_and_the_provider_signs_it_in_again() -> Result<()> {
    // Arrange: Sam signed up and in again through the provider (two web sessions), with a CLI sign-in and a personal
    // token, and an operator.
    let h = harness().await?;
    let (admin, _) = h.plain.register_as("ada@example.test", "Ada Lee").await?;
    h.plain.services.grant_operator("ada").await?;
    let session = sign_in_as_sam(&h).await?;
    let (access, refresh) = h.app.sign_in_cli(&session).await?;
    let made = h.app.make_personal_token(&session, "ci", None).await?;
    let personal = made.body["secret"].as_str().context("no secret")?.to_owned();
    let sam_id = me(&h.app, &session).await?.body["user"]["id"]
        .as_str()
        .context("no id")?
        .to_owned();
    let path = format!("/api/v1/operator/accounts/{sam_id}");

    // Act
    let ended = h
        .app
        .send(Method::POST, &format!("{path}/end-sign-ins"), Some(&admin), None)
        .await?;
    let session_after = me(&h.app, &session).await?;
    let access_after = h.app.send_bearer(Method::GET, "/api/v1/me", &access, None).await?;
    let personal_after = h.app.send_bearer(Method::GET, "/api/v1/me", &personal, None).await?;
    let refreshed = h
        .app
        .post_form(
            "/api/v1/oauth/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", common::CLI_CLIENT),
            ],
        )
        .await?;
    let listed = h
        .app
        .send(Method::GET, "/api/v1/operator/accounts", Some(&admin), None)
        .await?;
    let history = h
        .app
        .send(Method::GET, &format!("{path}/history"), Some(&admin), None)
        .await?;
    let started = begin(&h.app, None).await?;
    let signed_in_again = finish(&h, &started, sam()).await?;

    // Assert
    expect_that!(ended.status, eq(StatusCode::OK), "{}", ended.body);
    expect_that!(ended.body, eq(&json!({ "ended_sign_ins": 4 })));
    expect_that!(session_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(access_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(personal_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(refreshed.status, eq(StatusCode::BAD_REQUEST));
    let sam_row = listed.body["accounts"]
        .as_array()
        .and_then(|accounts| accounts.iter().find(|account| account["id"] == json!(sam_id)))
        .context("no row for sam")?;
    expect_that!(sam_row["kind"], eq(&json!("provider")));
    expect_that!(sam_row["deactivated"], eq(&json!(false)));
    expect_that!(
        sam_row["allowed_actions"],
        eq(&json!(["deactivate", "end_sign_ins", "history"]))
    );
    expect_that!(
        history.body["entries"][0]["description"],
        eq(&json!("Sign-ins ended by Ada Lee. 4 sign-ins ended."))
    );
    expect_that!(signed_in_again.session_cookie, some(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_operator_turns_a_provider_account_off_and_the_provider_cant_sign_it_in_until_it_is_back_on() -> Result<()> {
    // Arrange: Sam signed in through the provider, with a CLI sign-in and a personal token, and an operator.
    let h = harness().await?;
    let (admin, _) = h.plain.register_as("ada@example.test", "Ada Lee").await?;
    h.plain.services.grant_operator("ada").await?;
    let session = sign_in_as_sam(&h).await?;
    let (access, refresh) = h.app.sign_in_cli(&session).await?;
    let made = h.app.make_personal_token(&session, "ci", None).await?;
    let personal = made.body["secret"].as_str().context("no secret")?.to_owned();
    let sam_id = me(&h.app, &session).await?.body["user"]["id"]
        .as_str()
        .context("no id")?
        .to_owned();
    let path = format!("/api/v1/operator/accounts/{sam_id}");

    // Act
    let off = h
        .app
        .send(Method::POST, &format!("{path}/deactivate"), Some(&admin), None)
        .await?;
    let access_after = h.app.send_bearer(Method::GET, "/api/v1/me", &access, None).await?;
    let personal_after = h.app.send_bearer(Method::GET, "/api/v1/me", &personal, None).await?;
    let refreshed = h
        .app
        .post_form(
            "/api/v1/oauth/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", common::CLI_CLIENT),
            ],
        )
        .await?;
    let started = begin(&h.app, None).await?;
    let refused = finish(&h, &started, sam()).await?;
    let on = h
        .app
        .send(Method::POST, &format!("{path}/reactivate"), Some(&admin), None)
        .await?;
    let started = begin(&h.app, None).await?;
    let signed_in_again = finish(&h, &started, sam()).await?;

    // Assert
    expect_that!(off.status, eq(StatusCode::OK), "{}", off.body);
    expect_that!(off.body, eq(&json!({ "ended_sign_ins": 4 })));
    expect_that!(access_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(personal_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(refreshed.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(refused.status, eq(StatusCode::SEE_OTHER));
    expect_that!(location(&refused)?, eq(&refusal_location("account_turned_off")));
    expect_that!(refused.session_cookie, none());
    expect_that!(on.status, eq(StatusCode::NO_CONTENT));
    expect_that!(signed_in_again.session_cookie, some(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_accounts_cli_sign_in_ends_90_days_after_it_started_however_often_it_is_refreshed() -> Result<()> {
    // Arrange: Sam signed in through the provider and then on the command line.
    let h = harness().await?;
    let session = sign_in_as_sam(&h).await?;
    let (_, mut refresh_token) = h.app.sign_in_cli(&session).await?;

    // Act: refreshed every 29 days, then 5 minutes before the 90 days are up, then a minute after.
    let mut statuses = Vec::new();
    for _ in 0..3 {
        h.app.clock.advance(Duration::from_days(29));
        let refreshed = h.app.refresh(&refresh_token).await?;
        statuses.push(refreshed.status);
        refresh_token = refreshed.body["refresh_token"].as_str().unwrap_or_default().to_owned();
    }
    h.app.clock.advance(Duration::from_minutes(3 * 24 * 60 - 5));
    let last = h.app.refresh(&refresh_token).await?;
    let last_refresh_token = last.body["refresh_token"].as_str().unwrap_or_default().to_owned();
    h.app.clock.advance(Duration::from_minutes(6));
    let late = h.app.refresh(&last_refresh_token).await?;
    let started = begin(&h.app, None).await?;
    let fresh_session = finish(&h, &started, sam())
        .await?
        .session_cookie
        .context("no session cookie")?;
    let listed = h
        .app
        .send(Method::GET, "/api/v1/me/sign-ins", Some(&fresh_session), None)
        .await?;

    // Assert
    expect_that!(statuses, each(eq(&StatusCode::OK)));
    expect_that!(last.status, eq(StatusCode::OK), "{}", last.body);
    // The access token lasts only until the sign-in ends.
    expect_that!(last.body["expires_in"], eq(&json!(300)));
    expect_that!(late.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(late.body["error"], eq(&json!("invalid_grant")));
    expect_that!(
        late.body["error_description"].as_str().unwrap_or_default(),
        contains_substring("expired")
    );
    // The last refresh token expired with the sign-in, so it is no longer listed as live.
    expect_that!(listed.body["sign_ins"], eq(&json!([])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_accounts_cli_sign_in_counts_its_90_days_from_the_browser_sign_in_that_made_the_session()
-> Result<()> {
    // Arrange: Sam signed in through the provider, and 20 days later approved the command line with that session.
    let h = harness().await?;
    let session = sign_in_as_sam(&h).await?;
    h.app.clock.advance(Duration::from_days(20));
    let (_, mut refresh_token) = h.app.sign_in_cli(&session).await?;

    // Act: refreshed after 29 and 58 days, then a minute before 70 days after the exchange, then two minutes later.
    let mut statuses = Vec::new();
    for _ in 0..2 {
        h.app.clock.advance(Duration::from_days(29));
        let refreshed = h.app.refresh(&refresh_token).await?;
        statuses.push(refreshed.status);
        refresh_token = refreshed.body["refresh_token"].as_str().unwrap_or_default().to_owned();
    }
    h.app.clock.advance(Duration::from_minutes(12 * 24 * 60 - 1));
    let last = h.app.refresh(&refresh_token).await?;
    let last_refresh_token = last.body["refresh_token"].as_str().unwrap_or_default().to_owned();
    h.app.clock.advance(Duration::from_minutes(2));
    let late = h.app.refresh(&last_refresh_token).await?;

    // Assert
    expect_that!(statuses, each(eq(&StatusCode::OK)));
    expect_that!(last.status, eq(StatusCode::OK), "{}", last.body);
    expect_that!(late.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(late.body["error"], eq(&json!("invalid_grant")));
    expect_that!(
        late.body["error_description"].as_str().unwrap_or_default(),
        contains_substring("expired")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_accounts_code_from_a_session_older_than_90_days_is_refused_at_the_exchange() -> Result<()> {
    // Arrange: sessions last 120 days, and Sam signed in through the provider.
    let h = harness_with_session_ttl(Duration::from_days(120)).await?;
    let session = sign_in_as_sam(&h).await?;

    // Act: approved with the session 5 minutes before it is 90 days old, and 6 minutes later.
    h.app.clock.advance(Duration::from_minutes(90 * 24 * 60 - 5));
    let code = h.app.approve_cli(&session).await?;
    let in_time = h.app.exchange_code(&code).await?;
    h.app.clock.advance(Duration::from_minutes(6));
    let code = h.app.approve_cli(&session).await?;
    let late = h.app.exchange_code(&code).await?;

    // Assert
    expect_that!(in_time.status, eq(StatusCode::OK), "{}", in_time.body);
    // The first pair's access token lasts only until the sign-in ends.
    expect_that!(in_time.body["expires_in"], eq(&json!(300)));
    expect_that!(late.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(late.body["error"], eq(&json!("invalid_grant")));
    expect_that!(
        late.body["error_description"].as_str().unwrap_or_default(),
        contains_substring("expired")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_password_accounts_cli_sign_in_on_a_server_with_a_provider_lasts_while_it_is_refreshed_in_time() -> Result<()>
{
    // Arrange: Ada has a password account on a server that also signs people in through a provider.
    let h = harness().await?;
    let (session, _) = h.plain.register_as("ada@example.test", "Ada Lee").await?;
    h.app.clock.advance(Duration::from_days(20));
    let (_, mut refresh_token) = h.app.sign_in_cli(&session).await?;

    // Act: refreshed every 29 days, past the 90 days a provider account's sign-in lasts.
    let mut statuses = Vec::new();
    for _ in 0..4 {
        h.app.clock.advance(Duration::from_days(29));
        let refreshed = h.app.refresh(&refresh_token).await?;
        statuses.push(refreshed.status);
        refresh_token = refreshed.body["refresh_token"].as_str().unwrap_or_default().to_owned();
    }

    // Assert
    expect_that!(statuses, each(eq(&StatusCode::OK)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_that_cant_be_reached_sends_the_person_back_to_sign_in() -> Result<()> {
    let h = harness().await?;
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let issuer = format!("http://{}/", closed.local_addr()?);
    drop(closed);
    let app = h.plain.with_oidc(oidc::settings_for(&issuer)?);

    let response = start(&app, Some("/invite/abc")).await?;
    expect_that!(response.status, eq(StatusCode::SEE_OTHER));
    expect_that!(
        location(&response)?,
        eq(&format!(
            "{}&redirect=%2Finvite%2Fabc",
            refusal_location("provider_unreachable")
        ))
    );
    expect_that!(app.count_rows("oidc_sign_ins").await?, eq(0));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn starts_together_fetch_discovery_once() -> Result<()> {
    let h = harness().await?;

    let (first, second) = tokio::join!(start(&h.app, None), start(&h.app, None));

    expect_that!(first?.status, eq(StatusCode::SEE_OTHER));
    expect_that!(second?.status, eq(StatusCode::SEE_OTHER));
    expect_that!(h.provider.discoveries(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_start_that_goes_away_mid_fetch_still_keeps_the_discovery() -> Result<()> {
    let h = harness().await?;
    h.provider.slow_discovery();

    // Dropped once the provider has been asked, as when the client hangs up.
    tokio::select! {
        _ = start(&h.app, None) => anyhow::bail!("the start answered before the provider did"),
        () = async {
            while h.provider.discoveries() == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        } => {}
    }
    let next = start(&h.app, None).await?;

    expect_that!(next.status, eq(StatusCode::SEE_OTHER));
    expect_that!(h.provider.discoveries(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_failed_discovery_is_tried_again_only_after_a_minute() -> Result<()> {
    let h = harness().await?;
    h.provider.fail_discovery();
    start(&h.app, None).await?;

    let again = start(&h.app, None).await?;
    let within = h.provider.discoveries();
    h.app.clock.advance(Duration::from_minutes(1));
    start(&h.app, None).await?;

    expect_that!(location(&again)?, eq(&refusal_location("provider_unreachable")));
    expect_that!(within, eq(1));
    expect_that!(h.provider.discoveries(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_failed_refetch_for_a_rotated_key_leaves_the_kept_discovery_in_use() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    h.app.clock.advance(Duration::from_minutes(1));
    h.provider.rotate_key();
    h.provider.fail_discovery();

    let callback = finish(&h, &started, sam()).await?;
    let next = start(&h.app, None).await?;

    expect_that!(location(&callback)?, eq(&refusal_location("provider_refused")));
    expect_that!(next.status, eq(StatusCode::SEE_OTHER));
    expect_that!(h.provider.discoveries(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn discovery_is_fetched_again_once_it_is_five_minutes_old() -> Result<()> {
    let h = harness().await?;
    begin(&h.app, None).await?;

    h.app.clock.advance(Duration::from_minutes(4));
    begin(&h.app, None).await?;
    let within = h.provider.discoveries();
    h.app.clock.advance(Duration::from_minutes(1));
    begin(&h.app, None).await?;

    expect_that!(within, eq(1));
    expect_that!(h.provider.discoveries(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_token_signed_by_a_rotated_key_fetches_discovery_again_and_signs_in() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    h.app.clock.advance(Duration::from_minutes(1));
    h.provider.rotate_key();

    let callback = finish(&h, &started, sam()).await?;

    expect_that!(location(&callback)?, eq(&format!("{APP_URL}/login/provider")));
    expect_that!(h.provider.discoveries(), eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_rotated_key_within_a_minute_of_discovery_is_refused_without_a_fetch() -> Result<()> {
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    h.provider.rotate_key();

    let callback = finish(&h, &started, sam()).await?;

    expect_that!(location(&callback)?, eq(&refusal_location("provider_refused")));
    expect_that!(h.provider.discoveries(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn signing_out_a_known_person_goes_on_to_the_provider() -> Result<()> {
    let h = logout_harness(true).await?;
    let session = sign_in_as_sam(&h).await?;

    let out = sign_out(&h.app, &session).await?;
    let query = logout_query(&h, &out)?;
    expect_logout_query(&h, &query)?;
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn signing_out_a_new_person_goes_on_to_the_provider() -> Result<()> {
    let h = logout_harness(true).await?;
    let registered = sign_up(&h, None, "sam").await?;
    let session = registered.session_cookie.context("no session cookie")?;

    let out = sign_out(&h.app, &session).await?;
    let query = logout_query(&h, &out)?;
    expect_logout_query(&h, &query)?;
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn with_provider_logout_off_signing_out_stays_with_upheap() -> Result<()> {
    let h = harness().await?;
    h.provider.support_logout();
    // The username step keeps no token before it, and the session none after it.
    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;
    expect_that!(h.app.count_rows("oidc_sign_ins").await?, eq(1));
    expect_that!(h.app.count_id_tokens("oidc_sign_ins").await?, eq(0));
    let registered = register(&h.app, &started.cookie, "sam").await?;
    let session = registered.session_cookie.context("no session cookie")?;
    expect_that!(h.app.count_rows("sessions").await?, ge(1));
    expect_that!(h.app.count_id_tokens("sessions").await?, eq(0));

    let out = sign_out(&h.app, &session).await?;
    assert_signed_out_without_provider(&out);
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_without_an_end_session_endpoint_only_signs_out_of_upheap() -> Result<()> {
    let h = logout_harness(false).await?;
    let session = sign_in_as_sam(&h).await?;

    let out = sign_out(&h.app, &session).await?;
    assert_signed_out_without_provider(&out);
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_provider_that_is_down_only_signs_out_of_upheap() -> Result<()> {
    let h = logout_harness(true).await?;
    let session = sign_in_as_sam(&h).await?;
    h.provider.fail_discovery();

    let out = sign_out(&h.app, &session).await?;
    assert_signed_out_without_provider(&out);
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_local_person_signs_out_of_upheap_only_even_with_provider_logout_on() -> Result<()> {
    let h = logout_harness(true).await?;
    let (session, _) = h.plain.register("ada@example.test").await?;

    let out = sign_out(&h.app, &session).await?;
    assert_signed_out_without_provider(&out);
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_field_the_username_step_does_not_have_is_refused_and_the_step_can_be_finished() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let started = begin(&h.app, None).await?;
    finish(&h, &started, sam()).await?;

    // Act
    let refused = h
        .app
        .send_with(
            Method::POST,
            "/api/v1/auth/oidc/register",
            None,
            Some(json!({ "username": "sam", "display_name": "Sam" })),
            &[CSRF, ("cookie", &format!("__Host-upheap_oidc={}", started.cookie))],
        )
        .await?;
    let registered = register(&h.app, &started.cookie, "sam").await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(refused.session_cookie, none());
    expect_that!(registered.status, eq(StatusCode::CREATED), "{}", registered.body);
    Ok(())
}
