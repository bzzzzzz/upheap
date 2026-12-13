//! Personal tokens on a server with a provider: an account that signs in through it can't make one that never
//! expires, and the server caps the never-expiring ones such an account already had.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::oidc;
use common::{TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::json;

const ISSUER: &str = "https://issuer.example";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A server with a provider at [`ISSUER`] and a second one over the same database with none.
struct Harness {
    plain: TestApp,
    provider: TestApp,
}

async fn harness() -> Result<Harness> {
    let plain = TestApp::start().await?;
    let provider = plain.with_oidc(oidc::settings_for(ISSUER)?);
    Ok(Harness { plain, provider })
}

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = app.send(Method::GET, "/api/v1/me", Some(session), None).await?;
    Ok(me.body["user"]["id"].as_str().context("no id")?.to_owned())
}

async fn list(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me/personal-tokens", Some(session), None)
        .await
}

fn secret_of(response: &TestResponse) -> Result<String> {
    Ok(response.body["secret"].as_str().context("no secret")?.to_owned())
}

#[gtest]
#[tokio::test]
async fn a_provider_account_can_pick_only_expiring_tokens() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let (session, _) = h.plain.register("ada@example.test").await?;
    let id = user_id(&h.plain, &session).await?;
    h.plain.link_identity(&id, ISSUER, "subject-1").await?;

    // Act
    let never = h.provider.make_personal_token(&session, "ci", Some("never")).await?;
    let year = h.provider.make_personal_token(&session, "ci", Some("1_year")).await?;
    let listed = list(&h.provider, &session).await?;

    // Assert
    expect_that!(never.status, eq(StatusCode::UNPROCESSABLE_ENTITY), "{}", never.body);
    expect_that!(never.body["code"], eq(&json!("token_expiry_not_offered")));
    expect_that!(year.status, eq(StatusCode::CREATED), "{}", year.body);
    expect_that!(listed.body["tokens"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(listed.body["expiries"], eq(&json!(["30_days", "90_days", "1_year"])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_local_account_on_a_server_with_a_provider_can_still_pick_never() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let (session, _) = h.plain.register("ada@example.test").await?;

    // Act
    let never = h.provider.make_personal_token(&session, "ci", Some("never")).await?;
    let listed = list(&h.provider, &session).await?;

    // Assert
    expect_that!(never.status, eq(StatusCode::CREATED), "{}", never.body);
    expect_that!(
        listed.body["expiries"],
        eq(&json!(["30_days", "90_days", "1_year", "never"]))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn startup_caps_a_provider_accounts_never_token_a_year_out_and_nothing_else() -> Result<()> {
    // Arrange: Ada's never and 30-day tokens and Bo's never token, made while no provider was set up; then Ada
    // gets an identity at the provider.
    let h = harness().await?;
    let (ada, _) = h.plain.register("ada@example.test").await?;
    let (bo, _) = h.plain.register("bo@example.test").await?;
    let ada_never = h.plain.make_personal_token(&ada, "never", Some("never")).await?;
    let ada_30 = h.plain.make_personal_token(&ada, "30", Some("30_days")).await?;
    let bo_never = h.plain.make_personal_token(&bo, "never", Some("never")).await?;
    let ada_id = user_id(&h.plain, &ada).await?;
    h.plain.link_identity(&ada_id, ISSUER, "subject-1").await?;
    let started = h.provider.services.now().as_millis();

    // Act
    let without_provider = h.plain.services.cap_provider_personal_tokens().await?;
    let capped = h.provider.services.cap_provider_personal_tokens().await?;
    let again = h.provider.services.cap_provider_personal_tokens().await?;
    let listed = list(&h.provider, &ada).await?;
    let bo_listed = list(&h.provider, &bo).await?;
    h.provider.clock.advance(Duration::from_days(364));
    let still_works = h
        .provider
        .send_bearer(Method::GET, "/api/v1/me", &secret_of(&ada_never)?, None)
        .await?;
    h.provider.clock.advance(Duration::from_days(2));
    let ended = h
        .provider
        .send_bearer(Method::GET, "/api/v1/me", &secret_of(&ada_never)?, None)
        .await?;
    let bo_works = h
        .provider
        .send_bearer(Method::GET, "/api/v1/me", &secret_of(&bo_never)?, None)
        .await?;

    // Assert
    expect_that!(without_provider, eq(0));
    expect_that!(capped, eq(1));
    expect_that!(again, eq(0));
    let tokens = listed.body["tokens"].as_array().context("no tokens")?;
    let named = |name: &str| tokens.iter().find(|token| token["name"] == json!(name));
    expect_that!(
        named("never").map(|token| &token["expires_at"]),
        some(eq(&json!(started + 365 * DAY_MS)))
    );
    expect_that!(
        named("30").map(|token| &token["expires_at"]),
        some(eq(&ada_30.body["token"]["expires_at"]))
    );
    expect_that!(
        bo_listed.body["tokens"][0]["expires_at"],
        eq(&bo_never.body["token"]["expires_at"])
    );
    expect_that!(still_works.status, eq(StatusCode::OK), "{}", still_works.body);
    expect_that!(ended.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(bo_works.status, eq(StatusCode::OK));
    Ok(())
}
