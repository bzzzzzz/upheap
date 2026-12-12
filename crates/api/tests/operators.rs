//! The operator role and its endpoints: who may call them, the account list, turning a local account off and on,
//! ending an account's sign-ins, reset links and the history as an operator reads it.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use domain::Duration;
use googletest::prelude::*;
use serde_json::{Value, json};

const PASSWORD: &str = "a long test password";

async fn get(app: &TestApp, session: &str, path: &str) -> Result<TestResponse> {
    app.send(Method::GET, &format!("/api/v1{path}"), Some(session), None)
        .await
}

async fn post(app: &TestApp, session: &str, path: &str) -> Result<TestResponse> {
    app.send(Method::POST, &format!("/api/v1{path}"), Some(session), None)
        .await
}

async fn user_id(app: &TestApp, session: &str) -> Result<String> {
    let me = get(app, session, "/me").await?;
    Ok(me.body["user"]["id"].as_str().context("no user id")?.to_owned())
}

async fn login(app: &TestApp, email: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "login": email, "password": PASSWORD })),
    )
    .await
}

fn descriptions(history: &TestResponse) -> Vec<&str> {
    history.body["entries"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| entry["description"].as_str())
        .collect()
}

#[gtest]
#[tokio::test]
async fn a_caller_who_is_no_operator_gets_not_found_from_every_operator_endpoint() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let id = user_id(&app, &session).await?;
    let base = format!("/operator/accounts/{id}");

    // Act
    let me = get(&app, &session, "/me").await?;
    let responses = [
        get(&app, &session, "/operator/accounts").await?,
        get(&app, &session, &format!("{base}/sign-ins")).await?,
        post(&app, &session, &format!("{base}/deactivate")).await?,
        post(&app, &session, &format!("{base}/reactivate")).await?,
        post(&app, &session, &format!("{base}/end-sign-ins")).await?,
        post(&app, &session, &format!("{base}/reset-link")).await?,
        post(&app, &session, &format!("{base}/free-address")).await?,
        get(&app, &session, &format!("{base}/history")).await?,
    ];
    let anonymous = app.send(Method::GET, "/api/v1/operator/accounts", None, None).await?;

    // Assert
    expect_that!(me.body["operator"], eq(&json!(false)));
    for response in &responses {
        expect_that!(response.status, eq(StatusCode::NOT_FOUND));
        expect_that!(response.body["code"], eq(&json!("not_found")));
    }
    expect_that!(anonymous.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_operators_bearer_token_makes_no_reset_link_and_turns_nothing_off() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let base = format!("/api/v1/operator/accounts/{}", user_id(&app, &bo).await?);
    let (access, _) = app.sign_in_cli(&ada).await?;
    let made = app.make_personal_token(&ada, "ci", None).await?;
    let personal = made.body["secret"].as_str().context("no secret")?.to_owned();
    let writes = ["reset-link", "free-address", "deactivate", "reactivate", "end-sign-ins"]
        .map(|action| format!("{base}/{action}"));

    // Act
    let mut refused = Vec::new();
    for token in [&access, &personal] {
        for path in &writes {
            refused.push(app.send_bearer(Method::POST, path, token, None).await?);
        }
    }
    let listed = app
        .send_bearer(Method::GET, "/api/v1/operator/accounts", &personal, None)
        .await?;
    let bo_after = get(&app, &bo, "/me").await?;
    let history = app
        .send(Method::GET, &format!("{base}/history"), Some(&ada), None)
        .await?;
    let by_session = app
        .send(Method::POST, &format!("{base}/reset-link"), Some(&ada), None)
        .await?;

    // Assert
    expect_that!(refused.len(), eq(10));
    for response in &refused {
        expect_that!(response.status, eq(StatusCode::UNAUTHORIZED));
        expect_that!(response.body.get("url"), none());
    }
    expect_that!(listed.status, eq(StatusCode::OK));
    expect_that!(bo_after.status, eq(StatusCode::OK));
    expect_that!(descriptions(&history), is_empty());
    expect_that!(by_session.status, eq(StatusCode::OK));
    expect_that!(by_session.body["url"].as_str(), some(contains_substring("/reset/")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_operator_lists_every_account_and_losing_the_role_ends_it_at_once() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    let (_bo, _) = app.register_as("bo@example.test", "bo Park").await?;
    app.services.grant_operator("ada").await?;
    app.clock.advance(Duration::from_days(3));

    // Act
    let me = get(&app, &ada, "/me").await?;
    let listed = get(&app, &ada, "/operator/accounts").await?;
    app.services.remove_operator("ada").await?;
    let after = get(&app, &ada, "/operator/accounts").await?;

    // Assert
    expect_that!(me.body["operator"], eq(&json!(true)));
    expect_that!(listed.status, eq(StatusCode::OK));
    let accounts = listed.body["accounts"].as_array().context("no accounts")?;
    expect_that!(
        accounts.iter().map(|a| a["username"].clone()).collect::<Vec<_>>(),
        eq(&vec![json!("ada"), json!("bo")])
    );
    expect_that!(accounts[0]["kind"], eq(&json!("local")));
    expect_that!(accounts[0]["operator"], eq(&json!(true)));
    expect_that!(accounts[0]["address"], eq(&json!("not_verified")));
    expect_that!(accounts[0]["deactivated"], eq(&json!(false)));
    expect_that!(accounts[0]["last_sign_in_label"], eq(&json!("3 days ago")));
    expect_that!(accounts[1]["operator"], eq(&json!(false)));
    expect_that!(after.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn turning_an_account_off_ends_every_sign_in_and_blocks_the_next_one() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let (access, _) = app.sign_in_cli(&bo).await?;
    let made = app.make_personal_token(&bo, "ci", None).await?;
    let personal = made.body["secret"].as_str().context("no secret")?.to_owned();
    let bo_id = user_id(&app, &bo).await?;
    let base = format!("/operator/accounts/{bo_id}");

    // Act
    let counts = get(&app, &admin, &format!("{base}/sign-ins")).await?;
    let off = post(&app, &admin, &format!("{base}/deactivate")).await?;
    let off_again = post(&app, &admin, &format!("{base}/deactivate")).await?;
    let session_after = get(&app, &bo, "/me").await?;
    let access_after = app.send_bearer(Method::GET, "/api/v1/me", &access, None).await?;
    let personal_after = app.send_bearer(Method::GET, "/api/v1/me", &personal, None).await?;
    let refused = login(&app, "bo@example.test").await?;
    let listed = get(&app, &admin, "/operator/accounts").await?;
    let history = get(&app, &admin, &format!("{base}/history")).await?;

    // Assert
    expect_that!(counts.body, eq(&json!({ "sign_ins": 2, "personal_tokens": 1 })));
    expect_that!(off.status, eq(StatusCode::OK));
    expect_that!(off.body, eq(&json!({ "ended_sign_ins": 3 })));
    expect_that!(off_again.body, eq(&json!({ "ended_sign_ins": 0 })));
    expect_that!(session_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(access_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(personal_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(refused.status, eq(StatusCode::FORBIDDEN));
    expect_that!(refused.body["code"], eq(&json!("account_turned_off")));
    expect_that!(listed.body["accounts"][1]["deactivated"], eq(&json!(true)));
    expect_that!(
        descriptions(&history),
        elements_are![eq(&"Deactivated by Ada Lee. 3 sign-ins ended.")]
    );
    let own = app
        .services
        .list_account_history(
            service::Principal {
                user_id: domain::UserId::from_uuid(bo_id.parse()?),
                run: None,
                review: None,
                source: None,
            },
            None,
            50,
            &jiff::tz::TimeZone::UTC,
        )
        .await?;
    let own: Vec<&str> = own.entries.iter().map(|e| e.description.as_str()).collect();
    expect_that!(
        own,
        elements_are![eq(&"Turned off by whoever runs the server. 3 sign-ins ended.")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn ending_an_accounts_sign_ins_ends_each_kind_and_keeps_the_account_on() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let (access, refresh) = app.sign_in_cli(&bo).await?;
    let made = app.make_personal_token(&bo, "ci", None).await?;
    let personal = made.body["secret"].as_str().context("no secret")?.to_owned();
    let bo_id = user_id(&app, &bo).await?;
    let base = format!("/operator/accounts/{bo_id}");

    // Act
    let ended = post(&app, &admin, &format!("{base}/end-sign-ins")).await?;
    let session_after = get(&app, &bo, "/me").await?;
    let access_after = app.send_bearer(Method::GET, "/api/v1/me", &access, None).await?;
    let personal_after = app.send_bearer(Method::GET, "/api/v1/me", &personal, None).await?;
    let refreshed = app
        .post_form(
            "/api/v1/oauth/token",
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh),
                ("client_id", common::CLI_CLIENT),
            ],
        )
        .await?;
    let again = post(&app, &admin, &format!("{base}/end-sign-ins")).await?;
    let signed_in = login(&app, "bo@example.test").await?;
    let listed = get(&app, &admin, "/operator/accounts").await?;
    let history = get(&app, &admin, &format!("{base}/history")).await?;

    // Assert
    expect_that!(ended.status, eq(StatusCode::OK));
    expect_that!(ended.body, eq(&json!({ "ended_sign_ins": 3 })));
    expect_that!(session_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(access_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(personal_after.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(refreshed.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(again.body, eq(&json!({ "ended_sign_ins": 0 })));
    expect_that!(signed_in.status, eq(StatusCode::OK));
    expect_that!(listed.body["accounts"][1]["deactivated"], eq(&json!(false)));
    expect_that!(
        descriptions(&history),
        elements_are![
            eq(&"Sign-ins ended by Ada Lee. No sign-ins were open."),
            eq(&"Sign-ins ended by Ada Lee. 3 sign-ins ended."),
        ]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn ending_an_accounts_sign_ins_takes_back_its_agents_open_turns_and_keeps_its_agent_heaps() -> Result<()> {
    // Arrange: Bo's agent holds an item in Bo's heap, which is in Bo's agent heaps.
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, heap) = app.register_as("bo@example.test", "Bo Park").await?;
    let accepted = app.accept_heap(&bo, &heap).await?;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    let item = app
        .create_item(
            &bo,
            &heap,
            json!({ "title": "Rotate the certs", "send": { "reach": "one" } }),
        )
        .await?;
    assert_eq!(item.status, StatusCode::CREATED, "{}", item.body);
    let item_url = app.item_url(item.body["id"].as_str().context("no item id")?).await?;
    let held = app.send(Method::GET, &item_url, Some(&bo), None).await?;
    let bo_id = user_id(&app, &bo).await?;

    // Act
    let ended = post(&app, &admin, &format!("/operator/accounts/{bo_id}/end-sign-ins")).await?;
    let signed_in = login(&app, "bo@example.test").await?;
    let session = signed_in.session_cookie.context("no session")?;
    let read = app.send(Method::GET, &item_url, Some(&session), None).await?;
    let listed = app
        .send(Method::GET, "/api/v1/me/agent-heaps", Some(&session), None)
        .await?;

    // Assert
    expect_that!(held.body["turn"], not(eq(&Value::Null)));
    expect_that!(ended.status, eq(StatusCode::OK));
    expect_that!(read.body["turn"], eq(&Value::Null));
    expect_that!(listed.body["heaps"].as_array().map(Vec::len), some(eq(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_password_sign_in_while_the_account_is_turned_off_is_refused_or_ended() -> Result<()> {
    // Arrange: one account per round, since a turned-off account can't race again.
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    for round in 0..common::ROUNDS {
        let email = format!("person{round}@example.test");
        let (session, _) = app.register(&email).await?;
        let id = user_id(&app, &session).await?;
        let off = format!("/operator/accounts/{id}/deactivate");

        // Act
        let (signed_in, turned_off) = common::race(round, login(&app, &email), post(&app, &admin, &off)).await;
        let (signed_in, turned_off) = (signed_in?, turned_off?);
        let left_signed_in = match &signed_in.session_cookie {
            Some(session) => get(&app, session, "/me").await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(turned_off.status, eq(StatusCode::OK), "{}", turned_off.body);
        expect_that!(
            signed_in.status,
            any![eq(StatusCode::OK), eq(StatusCode::FORBIDDEN)],
            "{}",
            signed_in.body
        );
        expect_that!(left_signed_in, eq(false), "round {round}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn turning_an_account_back_on_lets_the_password_in_and_repeating_records_nothing() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let base = format!("/operator/accounts/{bo_id}");
    post(&app, &admin, &format!("{base}/deactivate")).await?;

    // Act
    let on = post(&app, &admin, &format!("{base}/reactivate")).await?;
    let on_again = post(&app, &admin, &format!("{base}/reactivate")).await?;
    let signed_in = login(&app, "bo@example.test").await?;
    let history = get(&app, &admin, &format!("{base}/history")).await?;

    // Assert
    expect_that!(on.status, eq(StatusCode::NO_CONTENT));
    expect_that!(on_again.status, eq(StatusCode::NO_CONTENT));
    expect_that!(signed_in.status, eq(StatusCode::OK));
    expect_that!(
        descriptions(&history),
        elements_are![
            eq(&"Reactivated by Ada Lee."),
            eq(&"Deactivated by Ada Lee. 1 sign-in ended."),
        ]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_reset_link_is_made_for_the_account_by_the_operator_and_cancels_the_older_one() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let path = format!("/operator/accounts/{bo_id}/reset-link");
    let older = app.make_reset_link("bo").await?;

    // Act
    let made = post(&app, &admin, &path).await?;
    let older_opened = app
        .send(Method::GET, &format!("/api/v1/password-resets/{older}"), None, None)
        .await?;
    let history = get(&app, &admin, &format!("/operator/accounts/{bo_id}/history")).await?;

    // Assert
    expect_that!(made.status, eq(StatusCode::OK));
    let url = made.body["url"].as_str().context("no url")?;
    expect_that!(url, starts_with("https://upheap.example/reset/"));
    expect_that!(
        made.body["expires_at"],
        eq(&json!(common::START + Duration::from_hours(1).as_millis()))
    );
    expect_that!(older_opened.body["state"], not(eq(&json!("working"))));
    expect_that!(descriptions(&history)[0], eq("Reset link made by Ada Lee."));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn without_scim_an_operator_turns_a_provider_account_off_and_on() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let issuer = "https://issuer.example";
    app.link_identity(&bo_id, issuer, "subject-1").await?;
    let with_provider = app.with_oidc(common::oidc::settings_for(issuer)?);
    let base = format!("/operator/accounts/{bo_id}");

    // Act
    let listed = get(&with_provider, &admin, "/operator/accounts").await?;
    let off = post(&with_provider, &admin, &format!("{base}/deactivate")).await?;
    let listed_off = get(&with_provider, &admin, "/operator/accounts").await?;
    let on = post(&with_provider, &admin, &format!("{base}/reactivate")).await?;
    let link = post(&with_provider, &admin, &format!("{base}/reset-link")).await?;

    // Assert
    expect_that!(listed.body["accounts"][1]["kind"], eq(&json!("provider")));
    expect_that!(
        listed.body["accounts"][1]["allowed_actions"],
        eq(&json!(["deactivate", "end_sign_ins", "history"]))
    );
    expect_that!(off.status, eq(StatusCode::OK));
    expect_that!(
        listed_off.body["accounts"][1]["allowed_actions"],
        eq(&json!(["reactivate", "end_sign_ins", "history"]))
    );
    expect_that!(listed_off.body["accounts"][1]["deactivated"], eq(&json!(true)));
    expect_that!(on.status, eq(StatusCode::NO_CONTENT));
    expect_that!(link.status, eq(StatusCode::CONFLICT));
    expect_that!(link.body["code"], eq(&json!("account_provider_managed")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn with_scim_a_provider_account_is_not_turned_off_but_an_earlier_turn_off_is_undone() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let issuer = "https://issuer.example";
    app.link_identity(&bo_id, issuer, "subject-1").await?;
    let without_scim = app.with_oidc(common::oidc::settings_for(issuer)?);
    let with_scim = app
        .with_scim_groups(
            common::oidc::settings_for(issuer)?,
            &[],
            "scim-token-of-at-least-32-characters",
        )
        .await?;
    let base = format!("/operator/accounts/{bo_id}");

    // Act
    let listed = get(&with_scim, &admin, "/operator/accounts").await?;
    let refused = post(&with_scim, &admin, &format!("{base}/deactivate")).await?;
    let turned_off = post(&without_scim, &admin, &format!("{base}/deactivate")).await?;
    let listed_off = get(&with_scim, &admin, "/operator/accounts").await?;
    let on = post(&with_scim, &admin, &format!("{base}/reactivate")).await?;
    let listed_on = get(&with_scim, &admin, "/operator/accounts").await?;

    // Assert
    expect_that!(
        listed.body["accounts"][1]["allowed_actions"],
        eq(&json!(["end_sign_ins", "history"]))
    );
    expect_that!(refused.status, eq(StatusCode::CONFLICT));
    expect_that!(refused.body["code"], eq(&json!("account_provider_managed")));
    expect_that!(turned_off.status, eq(StatusCode::OK));
    expect_that!(
        listed_off.body["accounts"][1]["allowed_actions"],
        eq(&json!(["reactivate", "end_sign_ins", "history"]))
    );
    expect_that!(on.status, eq(StatusCode::NO_CONTENT));
    expect_that!(listed_on.body["accounts"][1]["deactivated"], eq(&json!(false)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_reset_link_is_refused_while_only_the_provider_signs_people_in() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let provider_only = app.with_settings(service::Settings {
        password_sign_in: false,
        oidc: Some(common::oidc::settings_for("https://issuer.example")?),
        ..service::Settings::default()
    });

    // Act: the operator is a local account too, so the provider-only server refuses them first; read the answer
    // through the service instead.
    let refused = provider_only
        .services
        .create_operator_reset_link(
            service::Principal {
                user_id: domain::UserId::from_uuid(user_id(&app, &admin).await?.parse()?),
                run: None,
                review: None,
                source: None,
            },
            domain::UserId::from_uuid(bo_id.parse()?),
        )
        .await;

    // Assert
    expect_that!(
        refused,
        err(matches_pattern!(service::ServiceError::PasswordSignInOff { .. }))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn signing_in_sets_the_last_sign_in() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    app.clock.advance(Duration::from_days(20));

    // Act
    let before = get(&app, &admin, "/operator/accounts").await?;
    login(&app, "ada@example.test").await?;
    let after = get(&app, &admin, "/operator/accounts").await?;

    // Assert
    expect_that!(
        before.body["accounts"][0]["last_sign_in_label"],
        eq(&json!("2 weeks ago"))
    );
    expect_that!(
        after.body["accounts"][0]["last_sign_in_label"],
        eq(&Value::from("today"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_non_operator_gets_not_found_for_a_malformed_history_query_too() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (session, _) = app.register("ada@example.test").await?;
    let id = user_id(&app, &session).await?;

    // Act
    let bad_cursor = get(&app, &session, &format!("/operator/accounts/{id}/history?cursor=x")).await?;
    let bad_limit = get(&app, &session, &format!("/operator/accounts/{id}/history?limit=many")).await?;

    // Assert
    expect_that!(bad_cursor.status, eq(StatusCode::NOT_FOUND));
    expect_that!(bad_limit.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_list_says_which_actions_each_account_allows_and_the_endpoints_hold_to_it() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    let (ada, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (_bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let (cy, _) = app.register_as("cy@example.test", "Cy Moe").await?;
    let ada_id = user_id(&app, &ada).await?;
    let cy_id = user_id(&app, &cy).await?;
    post(&app, &ada, &format!("/operator/accounts/{cy_id}/deactivate")).await?;

    // Act
    let listed = get(&app, &ada, "/operator/accounts").await?;
    let own_off = post(&app, &ada, &format!("/operator/accounts/{ada_id}/deactivate")).await?;
    let own_end = post(&app, &ada, &format!("/operator/accounts/{ada_id}/end-sign-ins")).await?;
    let link_for_off = post(&app, &ada, &format!("/operator/accounts/{cy_id}/reset-link")).await?;

    // Assert
    let accounts = listed.body["accounts"].as_array().context("no accounts")?;
    let actions: Vec<Value> = accounts.iter().map(|a| a["allowed_actions"].clone()).collect();
    expect_that!(
        actions,
        eq(&vec![
            json!(["history"]),
            json!(["make_reset_link", "deactivate", "end_sign_ins", "history"]),
            json!(["reactivate", "end_sign_ins", "history"]),
        ])
    );
    expect_that!(own_off.status, eq(StatusCode::CONFLICT));
    expect_that!(own_off.body["code"], eq(&json!("own_account")));
    expect_that!(own_end.status, eq(StatusCode::CONFLICT));
    expect_that!(own_end.body["code"], eq(&json!("own_account")));
    expect_that!(link_for_off.status, eq(StatusCode::FORBIDDEN));
    expect_that!(link_for_off.body["code"], eq(&json!("account_turned_off")));
    Ok(())
}

/// A server with mail where Ada is an operator and Eve registered `victim@corp.test` and never confirmed it.
async fn operator_and_unconfirmed_eve(dir: &std::path::Path) -> Result<(TestApp, String, String)> {
    let plain = TestApp::start().await?;
    let (ada, _) = plain.register_as("ada@example.test", "Ada Lee").await?;
    plain.services.grant_operator("ada").await?;
    let app = plain.with_mail(dir)?;
    let registered = app
        .send(
            Method::POST,
            "/api/v1/auth/register",
            None,
            Some(json!({
                "email": "victim@corp.test",
                "username": "eve",
                "display_name": "Eve Fox",
                "password": PASSWORD,
            })),
        )
        .await?;
    anyhow::ensure!(
        registered.status == StatusCode::ACCEPTED,
        "register failed: {}",
        registered.body
    );
    let eve = app.services.find_account_by_login("eve").await?.id.to_string();
    Ok((app, ada, eve))
}

#[gtest]
#[tokio::test]
async fn freeing_an_unconfirmed_address_swaps_in_a_placeholder_and_cancels_the_confirmation_link() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let (app, ada, eve) = operator_and_unconfirmed_eve(dir.path()).await?;
    let mail = common::wait_for_mails(dir.path(), 1).await?;
    let (_, token) = mail[0].split_once("/confirm/").context("no link in the mail")?;
    let token: String = token
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let base = format!("/operator/accounts/{eve}");

    // Act
    let before = get(&app, &ada, "/operator/accounts").await?;
    let freed = post(&app, &ada, &format!("{base}/free-address")).await?;
    let after = get(&app, &ada, "/operator/accounts").await?;
    let history = get(&app, &ada, &format!("{base}/history")).await?;
    let confirmed = app
        .send(
            Method::POST,
            &format!("/api/v1/email-confirmations/{token}"),
            None,
            None,
        )
        .await?;

    // Assert
    let eve_in = |list: &TestResponse| -> Result<Value> {
        list.body["accounts"]
            .as_array()
            .context("no accounts")?
            .iter()
            .find(|account| account["username"] == json!("eve"))
            .cloned()
            .context("no eve")
    };
    let placeholder = format!("{}@freed.invalid", eve.replace('-', ""));
    expect_that!(eve_in(&before)?["address"], eq(&json!("unconfirmed")));
    expect_that!(
        eve_in(&before)?["allowed_actions"],
        eq(&json!([
            "make_reset_link",
            "deactivate",
            "free_address",
            "end_sign_ins",
            "history"
        ]))
    );
    expect_that!(freed.status, eq(StatusCode::NO_CONTENT));
    expect_that!(eve_in(&after)?["email"], eq(&json!(placeholder)));
    expect_that!(eve_in(&after)?["address"], eq(&json!("unconfirmed")));
    expect_that!(
        descriptions(&history),
        elements_are![eq(&format!(
            "Address freed by Ada Lee: victim@corp.test became {placeholder}."
        ))]
    );
    expect_that!(confirmed.status, eq(StatusCode::CONFLICT));
    expect_that!(confirmed.body["code"], eq(&json!("confirmation_link_cancelled")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_confirmed_or_provider_account_keeps_its_address_and_offers_no_free_address() -> Result<()> {
    // Arrange: Bo was made while mail was off, so his address counts as confirmed.
    let app = TestApp::start().await?;
    let (admin, _) = app.register_as("ada@example.test", "Ada Lee").await?;
    app.services.grant_operator("ada").await?;
    let (bo, _) = app.register_as("bo@example.test", "Bo Park").await?;
    let bo_id = user_id(&app, &bo).await?;
    let (cy, _) = app.register_as("cy@example.test", "Cy Moe").await?;
    let cy_id = user_id(&app, &cy).await?;
    let issuer = "https://issuer.example";
    app.link_identity(&cy_id, issuer, "subject-1").await?;
    let with_provider = app.with_oidc(common::oidc::settings_for(issuer)?);

    // Act
    let listed = get(&with_provider, &admin, "/operator/accounts").await?;
    let confirmed = post(
        &with_provider,
        &admin,
        &format!("/operator/accounts/{bo_id}/free-address"),
    )
    .await?;
    let provider = post(
        &with_provider,
        &admin,
        &format!("/operator/accounts/{cy_id}/free-address"),
    )
    .await?;
    let unknown = post(
        &with_provider,
        &admin,
        &format!("/operator/accounts/{}/free-address", uuid::Uuid::nil()),
    )
    .await?;
    let bo_after = get(&with_provider, &admin, "/operator/accounts").await?;

    // Assert
    let accounts = listed.body["accounts"].as_array().context("no accounts")?;
    for account in accounts {
        expect_that!(
            account["allowed_actions"]
                .as_array()
                .map(|actions| actions.contains(&json!("free_address"))),
            some(eq(false))
        );
    }
    expect_that!(accounts[1]["address"], eq(&json!("not_verified")));
    expect_that!(accounts[2]["address"], eq(&json!("confirmed")));
    expect_that!(confirmed.status, eq(StatusCode::CONFLICT));
    expect_that!(confirmed.body["code"], eq(&json!("address_confirmed")));
    expect_that!(provider.status, eq(StatusCode::CONFLICT));
    expect_that!(provider.body["code"], eq(&json!("account_provider_managed")));
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    expect_that!(bo_after.body["accounts"][1]["email"], eq(&json!("bo@example.test")));
    Ok(())
}
