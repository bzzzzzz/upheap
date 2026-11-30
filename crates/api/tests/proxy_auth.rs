//! The check of the ID token an SSO proxy forwards, against a fake issuer: what it accepts, what it refuses, the
//! leeway on the times, the keys it fetches and when it fetches them again.

mod common;

use std::collections::BTreeSet;

use anyhow::Result;
use chrono::{Duration as ChronoDuration, Utc};
use common::oidc::{CLIENT_ID, Claims, FakeProvider};
use domain::{Duration, Timestamp};
use googletest::prelude::*;
use serde_json::json;
use service::group_teams::Groups;
use service::proxy_auth::{ProxyAuth, ProxyAuthError};

fn proxy(provider: &FakeProvider) -> Result<ProxyAuth> {
    Ok(ProxyAuth::new("X-AUTHN-ID-TOKEN", &provider.issuer, CLIENT_ID)?)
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

    let claims = proxy.verify(&token, now()?).await;

    let claims = claims.map_err(anyhow::Error::from)?;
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

    let long_ago = proxy.verify(&long_ago, now()?).await;
    let just_now = proxy.verify(&just_now, now()?).await;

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

    let far = proxy.verify(&far, now()?).await;
    let near = proxy.verify(&near, now()?).await;

    expect_that!(far, err(pat!(ProxyAuthError::Invalid(_))));
    expect_that!(near, ok(anything()));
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
        proxy.verify(&wrong_audience, now()?).await,
        proxy.verify(&wrong_issuer, now()?).await,
        proxy.verify(&wrong_key, now()?).await,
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
    let first = proxy.verify(&provider.id_token(ana())?, t0).await;
    provider.rotate_key();
    let rotated = provider.id_token(ana())?;

    let too_soon = proxy.verify(&rotated, t0.checked_add(seconds(10)).unwrap_or(t0)).await;
    let later = proxy.verify(&rotated, t0.checked_add(seconds(61)).unwrap_or(t0)).await;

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
    let first = proxy.verify(&provider.id_token(ana())?, t0).await;
    provider.rotate_key();
    let rotated = provider.id_token(ana())?;

    // Polled once, which starts the fetch for the unknown key, then dropped, as when the client hangs up.
    let mut request = Box::pin(proxy.verify(&rotated, t0.checked_add(seconds(61)).unwrap_or(t0)));
    let pending = std::future::poll_fn(|cx| std::task::Poll::Ready(request.as_mut().poll(cx).is_pending())).await;
    drop(request);
    let after = proxy.verify(&rotated, t0.checked_add(seconds(62)).unwrap_or(t0)).await;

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
    let first = proxy.verify(&provider.id_token(ana())?, t0).await;
    // Another person's token, so it isn't remembered from the first check.
    let known = provider.id_token(Claims::verified("bo-sub", "bo@example.test", "Bo"))?;
    provider.rotate_key();
    let unknown = provider.id_token(ana())?;
    provider.fail_discovery();

    let unknown = proxy.verify(&unknown, t0.checked_add(seconds(61)).unwrap_or(t0)).await;
    let known = proxy.verify(&known, t0.checked_add(seconds(62)).unwrap_or(t0)).await;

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

    let result = proxy.verify(&token, now()?).await;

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
    let first = proxy.verify(&token, t0).await;
    // The token lasts an hour, and the leeway is a minute.
    let past_expiry = t0.checked_add(seconds(3600 + 61)).unwrap_or(t0);

    let again = proxy.verify(&token, past_expiry).await;

    expect_that!(first, ok(anything()));
    expect_that!(again, err(pat!(ProxyAuthError::Invalid(_))));
    Ok(())
}
