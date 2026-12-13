//! The check of the ID token an SSO proxy forwards, against a fake issuer: what it accepts, what it refuses, the
//! leeway on the times, the keys it fetches and when it fetches them again.

mod common;

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode, header};
use chrono::{Duration as ChronoDuration, Utc};
use common::oidc::{CLIENT_ID, Claims, FakeProvider};
use common::{CSRF, TestApp, TestResponse};
use domain::{Duration, Timestamp};
use googletest::prelude::*;
use serde_json::{Value, json};
use service::Clock;
use service::group_teams::Groups;
use service::operators::Operator;
use service::proxy_auth::{Audience, ProxyAuth, ProxyAuthError};

fn proxy(provider: &FakeProvider) -> Result<ProxyAuth> {
    Ok(ProxyAuth::new("X-AUTHN-ID-TOKEN", &provider.issuer, CLIENT_ID)?)
}

const CLI_CLIENT_ID: &str = "upheap-cli";

fn proxy_with_cli(provider: &FakeProvider) -> Result<ProxyAuth> {
    Ok(proxy(provider)?.with_cli(
        CLI_CLIENT_ID,
        "X-CLI-ID-TOKEN",
        Some("X-CLI-ACCESS-TOKEN"),
        "openid email profile offline_access",
    )?)
}

/// The fake signs with real time, so the checks are made as of now.
fn now() -> Result<Timestamp> {
    Timestamp::from_millis(Utc::now().timestamp_millis()).ok_or_else(|| anyhow::anyhow!("no time"))
}

fn ana() -> Claims {
    Claims::verified("ana-sub", "ana@example.test", "Ana").with_claim("groups", json!(["eng", "sre"]))
}

fn seconds(seconds: i64) -> Duration {
    Duration::from_millis(seconds * 1000)
}

#[gtest]
#[tokio::test]
async fn accepts_a_valid_token_and_reads_what_it_says() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let token = provider.id_token(ana())?;

    let claims = proxy.verify(&token, Audience::Proxy, now()?).await;

    let claims = claims.map_err(anyhow::Error::from)?.claims;
    expect_that!(claims.subject, eq("ana-sub"));
    expect_that!(claims.previous_subject, none());
    expect_that!(claims.email, some(eq("ana@example.test")));
    expect_that!(claims.email_verified, some(eq(true)));
    expect_that!(claims.name, some(eq("Ana")));
    expect_that!(
        claims.groups,
        some(eq(&Groups::Known(BTreeSet::from(["eng".to_owned(), "sre".to_owned()]))))
    );
    expect_that!(claims.id_token, eq(&token));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_expired_token_passes_only_within_the_leeway() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let expired = |ago: ChronoDuration| -> Result<String> {
        let mut claims = ana();
        claims.fault.expires_in = Some(-ago);
        provider.id_token(claims)
    };
    let long_ago = expired(ChronoDuration::minutes(2))?;
    let just_now = expired(ChronoDuration::seconds(30))?;

    let long_ago = proxy.verify(&long_ago, Audience::Proxy, now()?).await;
    let just_now = proxy.verify(&just_now, Audience::Proxy, now()?).await;

    expect_that!(long_ago, err(pat!(ProxyAuthError::Invalid(eq(&"expired")))));
    expect_that!(just_now, ok(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_token_not_valid_yet_passes_only_within_the_leeway() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let valid_from = |ahead: ChronoDuration| -> Result<String> {
        provider.id_token(ana().with_claim("nbf", json!((Utc::now() + ahead).timestamp())))
    };
    let far = valid_from(ChronoDuration::minutes(5))?;
    let near = valid_from(ChronoDuration::seconds(30))?;

    let far = proxy.verify(&far, Audience::Proxy, now()?).await;
    let near = proxy.verify(&near, Audience::Proxy, now()?).await;

    expect_that!(far, err(pat!(ProxyAuthError::Invalid(_))));
    expect_that!(near, ok(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn each_header_accepts_only_its_own_audience() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let with_cli = proxy_with_cli(&provider)?;
    let without_cli = proxy(&provider)?;
    let for_audience = |audience: &str| -> Result<String> {
        let mut claims = ana();
        claims.fault.audience = Some(audience.to_owned());
        provider.id_token(claims)
    };
    let cli = for_audience(CLI_CLIENT_ID)?;
    let third = for_audience("someone-else")?;
    let proxys = provider.id_token(ana())?;

    let accepted = with_cli.verify(&cli, Audience::Cli, now()?).await;
    let proxys_accepted = with_cli.verify(&proxys, Audience::Proxy, now()?).await;
    let refused_off = without_cli.verify(&cli, Audience::Cli, now()?).await;
    let refused_third = with_cli.verify(&third, Audience::Cli, now()?).await;
    let cli_as_proxys = with_cli.verify(&cli, Audience::Proxy, now()?).await;
    let proxys_as_cli = with_cli.verify(&proxys, Audience::Cli, now()?).await;

    expect_that!(accepted.map_err(anyhow::Error::from)?.claims.subject, eq("ana-sub"));
    expect_that!(proxys_accepted, ok(anything()));
    expect_that!(refused_off, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    expect_that!(refused_third, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    expect_that!(cli_as_proxys, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    expect_that!(proxys_as_cli, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_remembered_token_is_refused_for_the_other_audience() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy_with_cli(&provider)?;
    let mut claims = ana();
    claims.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = provider.id_token(claims)?;

    let first = proxy.verify(&cli, Audience::Cli, now()?).await;
    let again = proxy.verify(&cli, Audience::Cli, now()?).await;
    let other = proxy.verify(&cli, Audience::Proxy, now()?).await;

    expect_that!(first.map_err(anyhow::Error::from)?.new, eq(true));
    expect_that!(again.map_err(anyhow::Error::from)?.new, eq(false));
    expect_that!(other, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn refuses_a_token_for_someone_else_or_signed_with_another_key() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let faulted = |change: fn(&mut Claims)| -> Result<String> {
        let mut claims = ana();
        change(&mut claims);
        provider.id_token(claims)
    };
    let wrong_audience = faulted(|c| c.fault.audience = Some("someone-else".to_owned()))?;
    let wrong_issuer = faulted(|c| c.fault.issuer = Some("https://evil.example.test/".to_owned()))?;
    let wrong_key = faulted(|c| c.fault.wrong_key = true)?;

    let results = [
        proxy.verify(&wrong_audience, Audience::Proxy, now()?).await,
        proxy.verify(&wrong_issuer, Audience::Proxy, now()?).await,
        proxy.verify(&wrong_key, Audience::Proxy, now()?).await,
    ];

    let [audience, issuer, key] = results;
    expect_that!(audience, err(pat!(ProxyAuthError::Invalid(eq(&"wrong audience")))));
    expect_that!(issuer, err(pat!(ProxyAuthError::Invalid(eq(&"wrong issuer")))));
    expect_that!(key, err(pat!(ProxyAuthError::Invalid(eq(&"bad signature")))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn fetches_the_keys_again_for_an_unknown_key_only_after_a_minute() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let t0 = now()?;
    let first = proxy.verify(&provider.id_token(ana())?, Audience::Proxy, t0).await;
    provider.rotate_key();
    let rotated = provider.id_token(ana())?;

    let too_soon = proxy
        .verify(&rotated, Audience::Proxy, t0.checked_add(seconds(10)).unwrap_or(t0))
        .await;
    let later = proxy
        .verify(&rotated, Audience::Proxy, t0.checked_add(seconds(61)).unwrap_or(t0))
        .await;

    expect_that!(first, ok(anything()));
    expect_that!(too_soon, err(pat!(ProxyAuthError::Invalid(_))));
    expect_that!(later, ok(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_fetch_whose_request_went_away_still_brings_the_keys() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let t0 = now()?;
    let first = proxy.verify(&provider.id_token(ana())?, Audience::Proxy, t0).await;
    provider.rotate_key();
    let rotated = provider.id_token(ana())?;

    // Polled once, which starts the fetch for the unknown key, then dropped, as when the client hangs up.
    let mut request = Box::pin(proxy.verify(&rotated, Audience::Proxy, t0.checked_add(seconds(61)).unwrap_or(t0)));
    let pending = std::future::poll_fn(|cx| std::task::Poll::Ready(request.as_mut().poll(cx).is_pending())).await;
    drop(request);
    let after = proxy
        .verify(&rotated, Audience::Proxy, t0.checked_add(seconds(62)).unwrap_or(t0))
        .await;

    expect_that!(first, ok(anything()));
    expect_that!(pending, eq(true));
    // Within the minute of the dropped fetch, so these are its keys, not a new fetch's.
    expect_that!(after, ok(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_failed_fetch_keeps_the_keys_it_had() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let t0 = now()?;
    let first = proxy.verify(&provider.id_token(ana())?, Audience::Proxy, t0).await;
    // Another person's token, so it isn't remembered from the first check.
    let known = provider.id_token(Claims::verified("bo-sub", "bo@example.test", "Bo"))?;
    provider.rotate_key();
    let unknown = provider.id_token(ana())?;
    provider.fail_discovery();

    let unknown = proxy
        .verify(&unknown, Audience::Proxy, t0.checked_add(seconds(61)).unwrap_or(t0))
        .await;
    let known = proxy
        .verify(&known, Audience::Proxy, t0.checked_add(seconds(62)).unwrap_or(t0))
        .await;

    expect_that!(first, ok(anything()));
    expect_that!(unknown, err(pat!(ProxyAuthError::IssuerUnavailable(_))));
    expect_that!(known, ok(anything()));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_issuer_that_is_down_at_first_use_is_unavailable() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    provider.fail_discovery();
    let token = provider.id_token(ana())?;

    let result = proxy.verify(&token, Audience::Proxy, now()?).await;

    expect_that!(result, err(pat!(ProxyAuthError::IssuerUnavailable(_))));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_remembered_token_is_checked_again_once_it_has_expired() -> Result<()> {
    let provider = FakeProvider::start().await?;
    let proxy = proxy(&provider)?;
    let t0 = now()?;
    let token = provider.id_token(ana())?;
    let first = proxy.verify(&token, Audience::Proxy, t0).await;
    // The token lasts an hour, and the leeway is a minute.
    let past_expiry = t0.checked_add(seconds(3600 + 61)).unwrap_or(t0);

    let again = proxy.verify(&token, Audience::Proxy, past_expiry).await;

    expect_that!(first, ok(anything()));
    expect_that!(again, err(pat!(ProxyAuthError::Invalid(_))));
    Ok(())
}

// Through HTTP, behind the proxy.

const HEADER: &str = "x-authn-id-token";

struct Harness {
    provider: FakeProvider,
    /// The server without the proxy, for what is set up before switching to it.
    base: TestApp,
    app: TestApp,
}

async fn harness() -> Result<Harness> {
    let provider = FakeProvider::start().await?;
    let base = TestApp::start().await?;
    let app = base.with_proxy(proxy(&provider)?);
    Ok(Harness { provider, base, app })
}

/// A token for `claims` that is valid by the test server's clock, which is not the real one the fake signs with.
fn token(h: &Harness, mut claims: Claims) -> Result<String> {
    let skew = h.base.clock.now().as_millis() - Utc::now().timestamp_millis();
    let lifetime = claims.fault.expires_in.unwrap_or(ChronoDuration::hours(1));
    claims.fault.expires_in = Some(ChronoDuration::milliseconds(skew) + lifetime);
    h.provider.id_token(claims)
}

async fn call(
    app: &TestApp,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Result<TestResponse> {
    let mut headers = vec![CSRF];
    if let Some(token) = token {
        headers.push((HEADER, token));
    }
    app.send_with(method, path, None, body, &headers).await
}

async fn get(app: &TestApp, path: &str, token: Option<&str>) -> Result<TestResponse> {
    call(app, Method::GET, path, token, None).await
}

fn sam() -> Claims {
    Claims::verified("sam-sub", "sam@example.test", "Sam Doe").with_claim("groups", json!(["sre"]))
}

/// Sam's first request through the username step with `token`. Returns the response of the registration.
async fn register(app: &TestApp, token: &str) -> Result<TestResponse> {
    let pending = get(app, "/api/v1/auth/oidc/pending", Some(token)).await?;
    assert_eq!(pending.status, StatusCode::OK, "{}", pending.body);
    let registered = call(
        app,
        Method::POST,
        "/api/v1/auth/oidc/register",
        Some(token),
        Some(json!({ "username": "sam" })),
    )
    .await?;
    assert_eq!(registered.status, StatusCode::CREATED, "{}", registered.body);
    Ok(registered)
}

#[gtest]
#[tokio::test]
async fn a_new_person_picks_a_username_without_a_session_and_is_then_signed_in_by_the_header() -> Result<()> {
    let h = harness().await?;
    let token = token(&h, sam())?;

    let unknown = get(&h.app, "/api/v1/me", Some(&token)).await?;
    let pending = get(&h.app, "/api/v1/auth/oidc/pending", Some(&token)).await?;
    let registered = register(&h.app, &token).await?;
    let me = get(&h.app, "/api/v1/me", Some(&token)).await?;

    expect_that!(unknown.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(unknown.body["code"], eq(&json!("proxy_account_needed")));
    expect_that!(
        pending.body,
        eq(&json!({ "display_name": "Sam Doe", "email": "sam@example.test" }))
    );
    expect_that!(registered.headers.get(header::SET_COOKIE), none());
    expect_that!(registered.body["redirect"], eq(&Value::Null));
    expect_that!(me.status, eq(StatusCode::OK));
    expect_that!(me.body["user"]["username"], eq(&json!("sam")));
    expect_that!(registered.body["user"]["id"], eq(&me.body["user"]["id"]));
    // The person has an account now, so nothing is pending.
    let again = get(&h.app, "/api/v1/auth/oidc/pending", Some(&token)).await?;
    expect_that!(again.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_request_without_a_good_token_is_refused() -> Result<()> {
    let h = harness().await?;
    // A good token first, so the keys are fetched.
    get(&h.app, "/api/v1/me", Some(&token(&h, sam())?)).await?;
    let expired = token(&h, {
        let mut claims = sam();
        claims.fault.expires_in = Some(-ChronoDuration::minutes(5));
        claims
    })?;
    let wrong_audience = token(&h, {
        let mut claims = sam();
        claims.fault.audience = Some("someone-else".to_owned());
        claims
    })?;
    h.provider.rotate_key();
    let unknown_key = token(&h, sam())?;

    let missing = get(&h.app, "/api/v1/me", None).await?;
    let refused = [
        get(&h.app, "/api/v1/me", Some(&expired)).await?,
        get(&h.app, "/api/v1/me", Some(&wrong_audience)).await?,
        get(&h.app, "/api/v1/me", Some(&unknown_key)).await?,
    ];

    expect_that!(missing.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(missing.body["code"], eq(&json!("proxy_auth_missing")));
    for response in refused {
        expect_that!(response.status, eq(StatusCode::UNAUTHORIZED));
        expect_that!(response.body["code"], eq(&json!("proxy_auth_invalid")));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn groups_sync_once_per_new_token() -> Result<()> {
    // Arrange: Ops is managed by the group `sre`.
    let h = harness().await?;
    let app = ops_managed_by_sre(&h).await?;
    let with_group = token(&h, sam())?;
    let without_group = token(&h, sam().with_claim("groups", json!([])))?;

    // Act
    register(&app, &with_group).await?;
    let joined = get(&app, "/api/v1/me", Some(&with_group)).await?;
    let left = get(&app, "/api/v1/me", Some(&without_group)).await?;
    // The first token was synced already, so it doesn't put the person back.
    let first_again = get(&app, "/api/v1/me", Some(&with_group)).await?;

    // Assert
    expect_that!(in_ops(&joined), eq(true));
    expect_that!(in_ops(&left), eq(false));
    expect_that!(in_ops(&first_again), eq(false));
    let entries = app
        .audit_entries(left.body["user"]["id"].as_str().context("no user id")?)
        .await?;
    let actions: Vec<_> = entries.iter().map(|(action, _)| action.as_str()).collect();
    expect_that!(actions.iter().filter(|a| **a == "group_member_added").count(), eq(1));
    expect_that!(actions.iter().filter(|a| **a == "group_member_removed").count(), eq(1));
    Ok(())
}

/// Ana's team Ops, managed by the group `sre` on a proxy server over the same database as `h.base`.
async fn ops_managed_by_sre(h: &Harness) -> Result<TestApp> {
    let (ana, _) = h.base.register_as("ana@example.test", "Ana").await?;
    let created = h
        .base
        .send(
            Method::POST,
            "/api/v1/teams",
            Some(&ana),
            Some(json!({ "name": "Ops" })),
        )
        .await?;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    h.base
        .with_proxy_groups(proxy(&h.provider)?, &[("ops", &["sre"])])
        .await
}

fn in_ops(me: &TestResponse) -> bool {
    me.body["teams"]
        .as_array()
        .is_some_and(|teams| teams.iter().any(|team| team["slug"] == "ops"))
}

#[gtest]
#[tokio::test]
async fn a_token_the_username_step_saw_first_is_still_synced() -> Result<()> {
    // Arrange: Sam joined Ops through the group, and has since left the group.
    let h = harness().await?;
    let app = ops_managed_by_sre(&h).await?;
    let with_group = token(&h, sam())?;
    register(&app, &with_group).await?;
    let joined = get(&app, "/api/v1/me", Some(&with_group)).await?;
    let without_group = token(&h, sam().with_claim("groups", json!([])))?;

    // Act: the new token goes to the username step first, which checks and remembers it.
    let pending = get(&app, "/api/v1/auth/oidc/pending", Some(&without_group)).await?;
    let left = get(&app, "/api/v1/me", Some(&without_group)).await?;

    // Assert
    expect_that!(in_ops(&joined), eq(true));
    expect_that!(pending.status, eq(StatusCode::NOT_FOUND));
    expect_that!(left.status, eq(StatusCode::OK));
    expect_that!(in_ops(&left), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_older_token_never_synced_doesnt_put_the_person_back() -> Result<()> {
    // Arrange: Sam joined Ops through the group, holds back token A that names it, and token B, issued after A, took
    // them out of the group.
    let h = harness().await?;
    let app = ops_managed_by_sre(&h).await?;
    let first = token(&h, issued_before(sam(), 20))?;
    register(&app, &first).await?;
    let joined = get(&app, "/api/v1/me", Some(&first)).await?;
    let older = token(&h, issued_before(sam(), 10))?;
    let newer = token(&h, sam().with_claim("groups", json!([])))?;
    let left = get(&app, "/api/v1/me", Some(&newer)).await?;

    // Act
    let held_back = get(&app, "/api/v1/me", Some(&older)).await?;

    // Assert: A still signs Sam in, but its groups don't apply.
    expect_that!(in_ops(&joined), eq(true));
    expect_that!(in_ops(&left), eq(false));
    expect_that!(held_back.status, eq(StatusCode::OK));
    expect_that!(in_ops(&held_back), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_older_token_doesnt_undo_the_groups_of_the_registration() -> Result<()> {
    // Arrange: Sam left the group before registering, and holds back a token from before that names it.
    let h = harness().await?;
    let app = ops_managed_by_sre(&h).await?;
    let older = token(&h, issued_before(sam(), 10))?;
    let newer = token(&h, sam().with_claim("groups", json!([])))?;
    register(&app, &newer).await?;

    // Act
    let held_back = get(&app, "/api/v1/me", Some(&older)).await?;

    // Assert
    expect_that!(held_back.status, eq(StatusCode::OK));
    expect_that!(in_ops(&held_back), eq(false));
    Ok(())
}

/// `claims` in a token issued `minutes` before now.
fn issued_before(mut claims: Claims, minutes: i64) -> Claims {
    claims.fault.issued_before = Some(ChronoDuration::minutes(minutes));
    claims
}

#[gtest]
#[tokio::test]
async fn a_sync_that_failed_is_tried_again_on_the_next_request() -> Result<()> {
    // Arrange: Sam is not in Ops, and a token that names `sre` comes while the account is turned off.
    let h = harness().await?;
    let app = ops_managed_by_sre(&h).await?;
    let without_group = token(&h, sam().with_claim("groups", json!([])))?;
    let registered = register(&app, &without_group).await?;
    let user_id = domain::UserId::from_uuid(registered.body["user"]["id"].as_str().context("no user id")?.parse()?);
    let with_group = token(&h, sam())?;
    h.base.services.deactivate_account(Operator::Server, user_id).await?;
    let refused = get(&app, "/api/v1/me", Some(&with_group)).await?;

    // Act
    h.base.services.reactivate_account(Operator::Server, user_id).await?;
    let again = get(&app, "/api/v1/me", Some(&with_group)).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::FORBIDDEN));
    expect_that!(again.status, eq(StatusCode::OK));
    expect_that!(in_ops(&again), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_personal_token_is_made_with_the_header_and_then_works_without_it() -> Result<()> {
    let h = harness().await?;
    let token = token(&h, sam())?;
    register(&h.app, &token).await?;

    let made = call(
        &h.app,
        Method::POST,
        "/api/v1/me/personal-tokens",
        Some(&token),
        Some(json!({ "name": "ci" })),
    )
    .await?;
    expect_that!(made.status, eq(StatusCode::CREATED));
    let secret = made.body["secret"].as_str().context("no secret")?.to_owned();
    let me = h.app.send_bearer(Method::GET, "/api/v1/me", &secret, None).await?;

    expect_that!(me.status, eq(StatusCode::OK));
    expect_that!(me.body["user"]["username"], eq(&json!("sam")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_proxy_account_is_offered_no_never_expiring_personal_token() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let token = token(&h, sam())?;
    register(&h.app, &token).await?;

    // Act
    let never = call(
        &h.app,
        Method::POST,
        "/api/v1/me/personal-tokens",
        Some(&token),
        Some(json!({ "name": "ci", "expires_in": "never" })),
    )
    .await?;
    let listed = call(&h.app, Method::GET, "/api/v1/me/personal-tokens", Some(&token), None).await?;

    // Assert
    expect_that!(never.status, eq(StatusCode::UNPROCESSABLE_ENTITY), "{}", never.body);
    expect_that!(never.body["code"], eq(&json!("token_expiry_not_offered")));
    expect_that!(listed.body["expiries"], eq(&json!(["30_days", "90_days", "1_year"])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_cli_header_alone_makes_no_personal_token() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy(proxy_with_cli(&h.provider)?);
    register(&app, &token(&h, sam())?).await?;
    let mut for_cli = sam();
    for_cli.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = token(&h, for_cli)?;

    let made = app
        .send_with(
            Method::POST,
            "/api/v1/me/personal-tokens",
            None,
            Some(json!({ "name": "ci" })),
            &[CSRF, ("x-cli-id-token", &cli)],
        )
        .await?;

    expect_that!(made.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_cli_token_in_the_proxys_header_reaches_nothing() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy(proxy_with_cli(&h.provider)?);
    register(&app, &token(&h, sam())?).await?;
    let mut for_cli = sam();
    for_cli.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = token(&h, for_cli)?;

    let made = call(
        &app,
        Method::POST,
        "/api/v1/me/personal-tokens",
        Some(&cli),
        Some(json!({ "name": "ci" })),
    )
    .await?;
    let approved = call(
        &app,
        Method::POST,
        "/api/v1/oauth/authorize",
        Some(&cli),
        Some(common::cli_authorization()),
    )
    .await?;

    expect_that!(made.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(approved.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_cli_header_alone_makes_no_operator_write() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy(proxy_with_cli(&h.provider)?);
    let own = token(&h, sam())?;
    register(&app, &own).await?;
    h.base.services.grant_operator("sam").await?;
    let (bo, _) = h.base.register_as("bo@example.test", "Bo Park").await?;
    let bo_me = h.base.send(Method::GET, "/api/v1/me", Some(&bo), None).await?;
    let bo_id = bo_me.body["user"]["id"].as_str().context("no user id")?;
    let base = format!("/api/v1/operator/accounts/{bo_id}");
    let mut for_cli = sam();
    for_cli.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = token(&h, for_cli)?;

    let mut refused = Vec::new();
    for action in ["reset-link", "deactivate", "reactivate"] {
        refused.push(
            app.send_with(
                Method::POST,
                &format!("{base}/{action}"),
                None,
                None,
                &[CSRF, ("x-cli-id-token", &cli)],
            )
            .await?,
        );
    }
    let listed = app
        .send_with(
            Method::GET,
            "/api/v1/operator/accounts",
            None,
            None,
            &[CSRF, ("x-cli-id-token", &cli)],
        )
        .await?;
    let by_proxy = call(&app, Method::POST, &format!("{base}/reactivate"), Some(&own), None).await?;

    for response in &refused {
        expect_that!(response.status, eq(StatusCode::UNAUTHORIZED));
    }
    expect_that!(listed.status, eq(StatusCode::OK));
    expect_that!(by_proxy.status, eq(StatusCode::NO_CONTENT));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_blank_proxy_header_falls_through_to_the_cli_header() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy(proxy_with_cli(&h.provider)?);
    register(&app, &token(&h, sam())?).await?;
    let mut for_cli = sam();
    for_cli.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = token(&h, for_cli)?;

    let blank = me_with(&app, &[(HEADER, "  "), ("x-cli-id-token", &cli)]).await?;
    let bad = me_with(&app, &[(HEADER, "garbage"), ("x-cli-id-token", &cli)]).await?;

    expect_that!(blank.status, eq(StatusCode::OK));
    expect_that!(bad.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_cli_is_signed_in_with_the_header() -> Result<()> {
    let h = harness().await?;
    let token = token(&h, sam())?;
    register(&h.app, &token).await?;

    let approved = call(
        &h.app,
        Method::POST,
        "/api/v1/oauth/authorize",
        Some(&token),
        Some(common::cli_authorization()),
    )
    .await?;
    expect_that!(approved.status, eq(StatusCode::OK));
    let redirect = approved.body["redirect_to"].as_str().context("no redirect_to")?;
    let code = redirect
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("code="))
        .context("no code in redirect_to")?;
    let exchanged = h.app.exchange_code(code).await?;
    expect_that!(exchanged.status, eq(StatusCode::OK));
    let access = exchanged.body["access_token"].as_str().context("no access token")?;
    let me = h.app.send_bearer(Method::GET, "/api/v1/me", access, None).await?;

    expect_that!(me.status, eq(StatusCode::OK));
    expect_that!(me.body["user"]["username"], eq(&json!("sam")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_session_cookie_signs_nobody_in() -> Result<()> {
    let h = harness().await?;
    let (session, _) = h.base.register_as("ana@example.test", "Ana").await?;

    let me = h.app.send(Method::GET, "/api/v1/me", Some(&session), None).await?;

    expect_that!(me.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(me.body["code"], eq(&json!("proxy_auth_missing")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_header_does_not_replace_the_csrf_header() -> Result<()> {
    let h = harness().await?;
    let token = token(&h, sam())?;
    register(&h.app, &token).await?;
    let body = Some(json!({ "name": "Ops" }));

    let without = h
        .app
        .send_with(Method::POST, "/api/v1/teams", None, body.clone(), &[(HEADER, &token)])
        .await?;
    let with = h
        .app
        .send_with(Method::POST, "/api/v1/teams", None, body, &[(HEADER, &token), CSRF])
        .await?;

    expect_that!(without.status, eq(StatusCode::FORBIDDEN));
    expect_that!(without.body["code"], eq(&json!("csrf_header_missing")));
    expect_that!(with.status, eq(StatusCode::CREATED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_account_turned_off_is_refused_on_the_next_request_with_the_same_token() -> Result<()> {
    let h = harness().await?;
    let token = token(&h, sam())?;
    let registered = register(&h.app, &token).await?;
    let before = get(&h.app, "/api/v1/me", Some(&token)).await?;
    let user_id = registered.body["user"]["id"].as_str().context("no user id")?;

    h.app
        .services
        .deactivate_account(Operator::Server, domain::UserId::from_uuid(user_id.parse()?))
        .await?;
    let after = get(&h.app, "/api/v1/me", Some(&token)).await?;

    expect_that!(before.status, eq(StatusCode::OK));
    expect_that!(after.status, eq(StatusCode::FORBIDDEN));
    expect_that!(after.body["code"], eq(&json!("account_turned_off")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_username_step_refuses_an_unverified_email() -> Result<()> {
    let h = harness().await?;
    let mut claims = sam();
    claims.email_verified = Some(false);
    let token = token(&h, claims)?;

    let pending = get(&h.app, "/api/v1/auth/oidc/pending", Some(&token)).await?;

    expect_that!(pending.status, eq(StatusCode::FORBIDDEN));
    expect_that!(pending.body["code"], eq(&json!("email_unverified")));
    Ok(())
}

/// `GET /api/v1/me` with the given headers besides the CSRF one.
async fn me_with(app: &TestApp, headers: &[(&str, &str)]) -> Result<TestResponse> {
    let headers: Vec<_> = [CSRF].into_iter().chain(headers.iter().copied()).collect();
    app.send_with(Method::GET, "/api/v1/me", None, None, &headers).await
}

#[gtest]
#[tokio::test]
async fn the_cli_header_signs_in_a_registered_person_and_the_proxys_header_wins() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy(proxy_with_cli(&h.provider)?);
    register(&app, &token(&h, sam())?).await?;
    let mut for_cli = sam();
    for_cli.fault.audience = Some(CLI_CLIENT_ID.to_owned());
    let cli = token(&h, for_cli)?;
    let proxys = token(&h, sam())?;

    let by_cli = me_with(&app, &[("x-cli-id-token", &cli)]).await?;
    let both = me_with(&app, &[(HEADER, &proxys), ("x-cli-id-token", "garbage")]).await?;

    expect_that!(by_cli.status, eq(StatusCode::OK));
    expect_that!(by_cli.body["user"]["username"], eq(&json!("sam")));
    expect_that!(both.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_provider_answer_says_the_proxy_signs_people_in() -> Result<()> {
    let h = harness().await?;
    let with_logout = h
        .base
        .with_proxy(proxy(&h.provider)?.with_logout_url("https://sso.example.test/logout"));

    let with_cli = get(
        &h.base.with_proxy(proxy_with_cli(&h.provider)?),
        "/api/v1/auth/oidc",
        None,
    )
    .await?;
    let plain = get(&h.app, "/api/v1/auth/oidc", None).await?;
    let logout = get(&with_logout, "/api/v1/auth/oidc", None).await?;
    let none = get(&h.base, "/api/v1/auth/oidc", None).await?;

    expect_that!(
        plain.body,
        eq(
            &json!({ "label": "Single sign-on", "password_sign_in": false, "proxy": { "logout_url": null, "cli": null } })
        )
    );
    expect_that!(
        with_cli.body["proxy"]["cli"],
        eq(&json!({
            "issuer": h.provider.issuer,
            "client_id": "upheap-cli",
            "id_token_header": "x-cli-id-token",
            "access_token_header": "x-cli-access-token",
            "scopes": "openid email profile offline_access",
        }))
    );
    expect_that!(
        logout.body["proxy"]["logout_url"],
        eq(&json!("https://sso.example.test/logout"))
    );
    expect_that!(none.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn sign_out_goes_to_the_proxys_logout_url_when_there_is_one() -> Result<()> {
    let h = harness().await?;
    let with_logout = h
        .base
        .with_proxy(proxy(&h.provider)?.with_logout_url("https://sso.example.test/logout"));
    let token = token(&h, sam())?;
    register(&h.app, &token).await?;

    let out = call(&with_logout, Method::POST, "/api/v1/auth/logout", Some(&token), None).await?;
    let me = get(&with_logout, "/api/v1/me", Some(&token)).await?;
    let plain_out = call(&h.app, Method::POST, "/api/v1/auth/logout", Some(&token), None).await?;
    let plain_me = get(&h.app, "/api/v1/me", Some(&token)).await?;

    expect_that!(out.status, eq(StatusCode::OK));
    expect_that!(
        out.body,
        eq(&json!({ "provider_logout_url": "https://sso.example.test/logout" }))
    );
    expect_that!(me.body["allowed_actions"].to_string(), contains_substring("sign_out"));
    expect_that!(plain_out.status, eq(StatusCode::NO_CONTENT));
    expect_that!(
        plain_me.body["allowed_actions"].to_string(),
        not(contains_substring("sign_out"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_account_is_reached_by_the_previous_subject_after_the_claim_changes() -> Result<()> {
    let h = harness().await?;
    let by_sub = token(&h, sam())?;
    let registered = register(&h.app, &by_sub).await?;
    let by_oid = h.base.with_proxy(proxy(&h.provider)?.with_subject_claim("oid"));
    let moved = token(&h, sam().with_claim("oid", json!("sam-oid")))?;

    let me = get(&by_oid, "/api/v1/me", Some(&moved)).await?;

    expect_that!(me.status, eq(StatusCode::OK));
    expect_that!(me.body["user"]["id"], eq(&registered.body["user"]["id"]));
    // The identity moved, so a token with another `sub` and the same `oid` is the same person.
    let other_sub = token(
        &h,
        Claims::verified("sam-new-sub", "sam@example.test", "Sam Doe").with_claim("oid", json!("sam-oid")),
    )?;
    let again = get(&by_oid, "/api/v1/me", Some(&other_sub)).await?;
    expect_that!(again.body["user"]["id"], eq(&registered.body["user"]["id"]));
    Ok(())
}

const SCIM_TOKEN: &str = "scim-test-token-0123456789abcdef-0123456789";

/// The harness with SCIM on, and a push of Sam's SCIM user, active or not, which names him by his token's subject.
async fn push_sam(app: &TestApp, active: bool) -> Result<TestResponse> {
    let body = json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
        "userName": "sam@example.test",
        "externalId": "sam-sub",
        "active": active,
    });
    let authorization = format!("Bearer {SCIM_TOKEN}");
    let pushed = app
        .send_with(
            Method::POST,
            "/scim/v2/Users",
            None,
            Some(body),
            &[("authorization", authorization.as_str())],
        )
        .await?;
    assert_eq!(pushed.status, StatusCode::CREATED, "{}", pushed.body);
    Ok(pushed)
}

#[gtest]
#[tokio::test]
async fn a_person_scim_deactivated_before_registering_is_not_registered() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy_scim(proxy(&h.provider)?, SCIM_TOKEN);
    let token = token(&h, sam())?;
    push_sam(&app, false).await?;

    let registered = call(
        &app,
        Method::POST,
        "/api/v1/auth/oidc/register",
        Some(&token),
        Some(json!({ "username": "sam" })),
    )
    .await?;

    expect_that!(registered.status, eq(StatusCode::FORBIDDEN));
    expect_that!(registered.body["code"], eq(&json!("account_deactivated")));
    // Nothing was made: the person still has no account.
    let pending = get(&app, "/api/v1/auth/oidc/pending", Some(&token)).await?;
    expect_that!(pending.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_person_scim_deactivated_after_registering_is_refused_with_the_same_token() -> Result<()> {
    let h = harness().await?;
    let app = h.base.with_proxy_scim(proxy(&h.provider)?, SCIM_TOKEN);
    let token = token(&h, sam())?;
    register(&app, &token).await?;
    let before = get(&app, "/api/v1/me", Some(&token)).await?;

    push_sam(&app, false).await?;
    let after = get(&app, "/api/v1/me", Some(&token)).await?;

    expect_that!(before.status, eq(StatusCode::OK));
    expect_that!(after.status, eq(StatusCode::FORBIDDEN));
    expect_that!(after.body["code"], eq(&json!("account_deactivated")));
    Ok(())
}
