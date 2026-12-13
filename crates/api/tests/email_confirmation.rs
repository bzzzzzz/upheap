//! Confirming an address before sign-in, on a server with mail set up: registering, the refused sign-in and its new
//! link, the confirm endpoint, the other ways to confirm, and what is recorded.

mod common;

use std::path::Path;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode};
use common::{TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

const PASSWORD: &str = "a long test password";
const EMAIL: &str = "ada@example.test";

fn body(email: &str) -> Value {
    json!({
        "email": email,
        "username": common::username_for(email),
        "display_name": "Ada",
        "password": PASSWORD,
    })
}

async fn register(app: &TestApp, email: &str) -> Result<TestResponse> {
    app.send(Method::POST, "/api/v1/auth/register", None, Some(body(email)))
        .await
}

async fn sign_in(app: &TestApp, login: &str, password: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({ "login": login, "password": password })),
    )
    .await
}

async fn confirm(app: &TestApp, token: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        &format!("/api/v1/email-confirmations/{token}"),
        None,
        None,
    )
    .await
}

async fn me(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me", Some(session), None).await
}

fn problem_code(response: &TestResponse) -> &str {
    response.body["code"].as_str().unwrap_or_default()
}

/// The confirmation token in a mail's text.
fn token_in(mail: &str) -> Result<String> {
    let (_, after) = mail.split_once("/confirm/").context("no link in the mail")?;
    Ok(after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect())
}

/// The token of the `n`th mail (1 for the first) to arrive in `dir`.
async fn token_of_mail(dir: &Path, n: usize) -> Result<String> {
    token_in(&common::wait_for_mails(dir, n).await?[n - 1])
}

#[gtest]
#[tokio::test]
async fn an_account_confirms_before_it_signs_in_and_the_link_works_once() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;

    // Act
    let registered = register(&app, EMAIL).await?;
    let mails = common::wait_for_mails(dir.path(), 1).await?;
    let first = token_in(&mails[0])?;
    let refused = sign_in(&app, EMAIL, PASSWORD).await?;
    // Three more presses of "Send it again", each a counted sign-in, then a wrong password: the fifth attempt.
    for _ in 0..3 {
        sign_in(&app, EMAIL, PASSWORD).await?;
    }
    let wrong = sign_in(&app, EMAIL, "not the password").await?;
    // Each refused sign-in mailed a new link, which cancelled the one before.
    let token = token_of_mail(dir.path(), 5).await?;
    let cancelled = confirm(&app, &first).await?;
    let confirmed = confirm(&app, &token).await?;
    let cookie = confirmed.session_cookie.clone().context("no session cookie")?;
    let current = me(&app, &cookie).await?;
    // Confirming cleared the count, so this sixth attempt isn't refused as too many.
    let signed_in = sign_in(&app, EMAIL, PASSWORD).await?;
    let again = confirm(&app, &token).await?;

    // Assert
    expect_that!(registered.status, eq(StatusCode::ACCEPTED), "{}", registered.body);
    expect_that!(registered.session_cookie, none());
    expect_that!(registered.body, eq(&json!({ "email": EMAIL })));
    expect_that!(mails[0], contains_substring("To: ada@example.test"));
    expect_that!(mails[0], contains_substring("Subject: Confirm your Upheap address"));
    expect_that!(
        mails[0],
        contains_substring("Someone made the account @ada on upheap.example.test with this address.")
    );
    expect_that!(mails[0], contains_substring("https://upheap.example.test/confirm/"));
    expect_that!(refused.status, eq(StatusCode::FORBIDDEN));
    expect_that!(problem_code(&refused), eq("email_not_confirmed"));
    expect_that!(
        refused.body["title"],
        eq(&json!("Confirm your address first: we mailed you a new link."))
    );
    expect_that!(refused.session_cookie, none());
    expect_that!(wrong.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(problem_code(&wrong), eq("invalid_credentials"));
    expect_that!(problem_code(&cancelled), eq("confirmation_link_cancelled"));
    expect_that!(confirmed.status, eq(StatusCode::OK), "{}", confirmed.body);
    expect_that!(confirmed.body["email"], eq(&json!(EMAIL)));
    expect_that!(current.status, eq(StatusCode::OK));
    expect_that!(current.body["user"]["username"], eq(&json!("ada")));
    expect_that!(signed_in.status, eq(StatusCode::OK));
    expect_that!(again.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&again), eq("confirmation_link_used"));
    expect_that!(again.body["title"], eq(&json!("This link was already used.")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refused_sign_in_mails_a_new_link_and_cancels_the_earlier_one() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let first = token_of_mail(dir.path(), 1).await?;

    // Act
    let refused = sign_in(&app, "ada", PASSWORD).await?;
    let second = token_of_mail(dir.path(), 2).await?;
    let old = confirm(&app, &first).await?;
    let new = confirm(&app, &second).await?;

    // Assert
    expect_that!(refused.status, eq(StatusCode::FORBIDDEN));
    expect_that!(first, not(eq(&second)));
    expect_that!(old.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&old), eq("confirmation_link_cancelled"));
    expect_that!(
        old.body["title"],
        eq(&json!(
            "This link no longer works: a newer one was asked for, or the account changed since."
        ))
    );
    expect_that!(new.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_taken_address_answers_as_a_free_one_and_mails_its_owner() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    let first = register(&app, EMAIL).await?;
    common::wait_for_mails(dir.path(), 1).await?;
    let mut again = body(EMAIL);
    again["username"] = json!("grace");
    again["password"] = json!("another long password");

    // Act
    let taken = app
        .send(Method::POST, "/api/v1/auth/register", None, Some(again))
        .await?;
    let mails = common::wait_for_mails(dir.path(), 2).await?;
    let signed_in = sign_in(&app, "grace", "another long password").await?;

    // Assert
    expect_that!(taken.status, eq(StatusCode::ACCEPTED));
    expect_that!(taken.body, eq(&first.body));
    expect_that!(taken.body, eq(&json!({ "email": EMAIL })));
    expect_that!(taken.session_cookie.is_none(), eq(true));
    expect_that!(std::fs::read_dir(dir.path())?.count(), eq(2));
    expect_that!(mails[1], contains_substring(format!("To: {EMAIL}")));
    expect_that!(
        mails[1],
        contains_substring("Subject: Someone tried to sign up with your Upheap address")
    );
    expect_that!(
        mails[1],
        contains_substring(format!("@{}", common::username_for(EMAIL)))
    );
    expect_that!(mails[1], not(contains_substring("/confirm/")));
    expect_that!(signed_in.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_owner_gets_five_notices_in_a_window_and_the_answer_stays_the_same() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    common::wait_for_mails(dir.path(), 1).await?;

    // Act
    let mut answers = Vec::new();
    for n in 0..6 {
        let mut again = body(EMAIL);
        again["username"] = json!(format!("grace{n}"));
        answers.push(
            app.send(Method::POST, "/api/v1/auth/register", None, Some(again))
                .await?,
        );
    }
    // A reset mail after them, so that once it is in, any sixth notice would be too.
    app.send(
        Method::POST,
        "/api/v1/password-resets",
        None,
        Some(json!({ "email": EMAIL })),
    )
    .await?;
    let mails = common::wait_for_mails(dir.path(), 7).await?;

    // Assert
    for answer in &answers {
        expect_that!(answer.status, eq(StatusCode::ACCEPTED));
        expect_that!(answer.body, eq(&json!({ "email": EMAIL })));
    }
    expect_that!(mails.iter().filter(|m| m.contains("/reset/")).count(), eq(1));
    expect_that!(std::fs::read_dir(dir.path())?.count(), eq(7));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_taken_address_with_a_taken_username_is_refused_for_the_username() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    common::wait_for_mails(dir.path(), 1).await?;

    // Act
    let taken = register(&app, EMAIL).await?;

    // Assert
    expect_that!(taken.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&taken), eq("handle_taken"));
    expect_that!(taken.body["field"], eq(&json!("username")));
    expect_that!(std::fs::read_dir(dir.path())?.count(), eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn registering_through_an_invite_waits_for_the_confirmation_and_then_the_user_is_a_member() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let plain = TestApp::start().await?;
    let (ana, _) = plain.register_as("ana@example.test", "Ana").await?;
    let app = plain.with_mail(dir.path())?;
    let created = app
        .send(
            Method::POST,
            "/api/v1/teams",
            Some(&ana),
            Some(json!({ "name": "Ops" })),
        )
        .await?;
    let team_id = created.body["id"].as_str().context("team has no id")?.to_owned();
    let team_url = app.team_url(&team_id).await?;
    let link = app
        .send(Method::POST, &format!("{team_url}/invite-links"), Some(&ana), None)
        .await?;
    let invite = link.body["token"].as_str().context("link has no token")?.to_owned();

    // Act
    let registered = app
        .send(
            Method::POST,
            &format!("/api/v1/invites/{invite}/register"),
            None,
            Some(body(EMAIL)),
        )
        .await?;
    let token = token_of_mail(dir.path(), 1).await?;
    let confirmed = confirm(&app, &token).await?;
    let cookie = confirmed.session_cookie.context("no session cookie")?;
    let ops = app.send(Method::GET, "/api/v1/teams/ops", Some(&cookie), None).await?;

    // Assert
    expect_that!(registered.status, eq(StatusCode::ACCEPTED), "{}", registered.body);
    expect_that!(registered.session_cookie, none());
    expect_that!(registered.body, eq(&json!({ "email": EMAIL })));
    expect_that!(ops.status, eq(StatusCode::OK), "{}", ops.body);
    expect_that!(ops.body["role"], eq(&json!("member")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_link_ends_after_a_day_and_an_unknown_token_is_not_found() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;

    // Act
    app.clock.advance(domain::Duration::from_hours(24));
    let late = confirm(&app, &token).await?;
    let unknown = confirm(&app, &"a".repeat(43)).await?;
    let malformed = confirm(&app, "short").await?;

    // Assert
    expect_that!(late.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&late), eq("confirmation_link_ended"));
    expect_that!(late.body["title"], eq(&json!("This link has ended.")));
    expect_that!(unknown.status, eq(StatusCode::NOT_FOUND));
    expect_that!(malformed.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_operators_reset_link_confirms_the_address_too() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let reset = app.make_reset_link("ada").await?;

    // Act
    let set = app
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{reset}"),
            None,
            Some(json!({ "password": "another long password" })),
        )
        .await?;
    let signed_in = sign_in(&app, EMAIL, "another long password").await?;

    // Assert
    expect_that!(set.status, eq(StatusCode::OK), "{}", set.body);
    expect_that!(signed_in.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn confirming_is_in_the_account_history() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    let confirmed = confirm(&app, &token).await?;
    let cookie = confirmed.session_cookie.context("no session cookie")?;

    // Act
    let history = app.send(Method::GET, "/api/v1/me/history", Some(&cookie), None).await?;

    // Assert
    let entries = history.body["entries"].as_array().cloned().unwrap_or_default();
    let kinds: Vec<_> = entries.iter().filter_map(|entry| entry["kind"].as_str()).collect();
    let descriptions: Vec<_> = entries
        .iter()
        .filter_map(|entry| entry["description"].as_str())
        .collect();
    expect_that!(kinds, elements_are![eq(&"email_confirmed")]);
    expect_that!(
        descriptions,
        elements_are![eq(&"Address confirmed with the mailed link.")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_operator_confirming_is_in_the_account_history_and_signs_in_after() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;

    // Act
    app.services.confirm_email_by_operator("ada").await?;
    let signed_in = sign_in(&app, EMAIL, PASSWORD).await?;
    let cookie = signed_in.session_cookie.clone().context("no session cookie")?;
    let history = app.send(Method::GET, "/api/v1/me/history", Some(&cookie), None).await?;

    // Assert
    expect_that!(signed_in.status, eq(StatusCode::OK), "{}", signed_in.body);
    expect_that!(
        history.body["entries"][0]["description"],
        eq(&json!("Address confirmed by whoever runs the server."))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn without_mail_registering_signs_in_and_an_unconfirmed_account_signs_in() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let plain = TestApp::start().await?;
    register(&plain.with_mail(dir.path())?, EMAIL).await?;

    // Act
    let signed_in = sign_in(&plain, EMAIL, PASSWORD).await?;
    let registered = register(&plain, "grace@example.test").await?;

    // Assert
    expect_that!(signed_in.status, eq(StatusCode::OK));
    expect_that!(registered.status, eq(StatusCode::CREATED));
    Ok(())
}

async fn change_address(app: &TestApp, login: &str, password: &str, email: &str) -> Result<TestResponse> {
    app.send(
        Method::POST,
        "/api/v1/auth/confirmation-address",
        None,
        Some(json!({ "login": login, "password": password, "email": email })),
    )
    .await
}

#[gtest]
#[tokio::test]
async fn an_unconfirmed_account_changes_its_address_and_confirms_the_new_link() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    let first = token_of_mail(dir.path(), 1).await?;

    // Act
    let changed = change_address(&app, "ada@exmaple.test", PASSWORD, "  Ada@Example.test ").await?;
    let mails = common::wait_for_mails(dir.path(), 2).await?;
    let second = token_in(&mails[1])?;
    let old = confirm(&app, &first).await?;
    let confirmed = confirm(&app, &second).await?;
    let cookie = confirmed.session_cookie.clone().context("no session cookie")?;
    let signed_in = sign_in(&app, EMAIL, PASSWORD).await?;
    let history = app.send(Method::GET, "/api/v1/me/history", Some(&cookie), None).await?;

    // Assert
    expect_that!(changed.status, eq(StatusCode::ACCEPTED), "{}", changed.body);
    expect_that!(changed.body, eq(&json!({ "email": EMAIL, "username": "ada" })));
    expect_that!(mails[1], contains_substring("To: ada@example.test"));
    expect_that!(problem_code(&old), eq("confirmation_link_cancelled"));
    expect_that!(confirmed.status, eq(StatusCode::OK), "{}", confirmed.body);
    expect_that!(signed_in.status, eq(StatusCode::OK));
    let entries = history.body["entries"].as_array().cloned().unwrap_or_default();
    let kinds: Vec<_> = entries.iter().filter_map(|entry| entry["kind"].as_str()).collect();
    expect_that!(kinds, elements_are![eq(&"email_confirmed"), eq(&"email_changed")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_taken_address_answers_the_same_and_changes_nothing() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    let first = token_of_mail(dir.path(), 1).await?;
    let other = register(&app, "grace@example.test").await?;
    common::wait_for_mails(dir.path(), 2).await?;

    // Act
    let changed = change_address(&app, "ada", PASSWORD, "grace@example.test").await?;
    let mailed = std::fs::read_dir(dir.path())?.count();
    let confirmed = confirm(&app, &first).await?;
    let signed_in = sign_in(&app, "ada@exmaple.test", PASSWORD).await?;

    // Assert
    expect_that!(other.status, eq(StatusCode::ACCEPTED));
    expect_that!(changed.status, eq(StatusCode::ACCEPTED), "{}", changed.body);
    expect_that!(
        changed.body,
        eq(&json!({ "email": "grace@example.test", "username": "ada" }))
    );
    expect_that!(mailed, eq(2));
    // The earlier link wasn't cancelled, and the account still has the address it was made with.
    expect_that!(confirmed.status, eq(StatusCode::OK), "{}", confirmed.body);
    expect_that!(signed_in.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn changing_the_address_with_a_wrong_password_is_refused_and_mails_nothing() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    common::wait_for_mails(dir.path(), 1).await?;

    // Act
    let changed = change_address(&app, "ada", "not the password", EMAIL).await?;
    let refused = sign_in(&app, "ada@exmaple.test", PASSWORD).await?;

    // Assert
    expect_that!(changed.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(problem_code(&changed), eq("invalid_credentials"));
    expect_that!(problem_code(&refused), eq("email_not_confirmed"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn changing_the_address_is_limited_like_signing_in() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;

    // Act
    let mut statuses = Vec::new();
    for _ in 0..5 {
        statuses.push(change_address(&app, "ada", "not the password", EMAIL).await?.status);
    }
    let limited = change_address(&app, "ada", PASSWORD, EMAIL).await?;

    // Assert
    expect_that!(statuses, each(eq(&StatusCode::UNAUTHORIZED)));
    expect_that!(limited.status, eq(StatusCode::TOO_MANY_REQUESTS));
    expect_that!(problem_code(&limited), eq("too_many_attempts"));
    expect_that!(limited.headers.contains_key("retry-after"), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn changed_addresses_dont_start_the_accounts_address_changes_over() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    for n in 0..5 {
        let changed = change_address(&app, "ada", PASSWORD, &format!("ada{n}@example.test")).await?;
        assert_eq!(changed.status, StatusCode::ACCEPTED);
    }
    common::wait_for_mails(dir.path(), 6).await?;

    // Act
    let sixth = change_address(&app, "ada", PASSWORD, EMAIL).await?;

    // Assert
    expect_that!(sixth.status, eq(StatusCode::TOO_MANY_REQUESTS));
    expect_that!(problem_code(&sixth), eq("too_many_attempts"));
    expect_that!(sixth.headers.contains_key("retry-after"), eq(true));
    expect_that!(std::fs::read_dir(dir.path())?.count(), eq(6));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn corrections_before_confirming_count_against_changes_asked_after() -> Result<()> {
    // Arrange: five corrections, then the last one's link confirms and signs in.
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    for n in 0..5 {
        change_address(&app, "ada", PASSWORD, &format!("ada{n}@example.test")).await?;
    }
    let confirmed = confirm(&app, &token_of_mail(dir.path(), 6).await?).await?;
    let session = confirmed.session_cookie.clone().context("no session cookie")?;

    // Act
    let asked = app
        .send(
            Method::POST,
            "/api/v1/me/email-changes",
            Some(&session),
            Some(json!({ "email": EMAIL, "current_password": PASSWORD })),
        )
        .await?;

    // Assert
    expect_that!(confirmed.status, eq(StatusCode::OK), "{}", confirmed.body);
    expect_that!(asked.status, eq(StatusCode::TOO_MANY_REQUESTS));
    expect_that!(problem_code(&asked), eq("too_many_attempts"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_confirmed_account_cant_change_its_address_this_way() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    app.services.confirm_email_by_operator("ada").await?;

    // Act
    let changed = change_address(&app, "ada", PASSWORD, "grace@example.test").await?;
    let signed_in = sign_in(&app, EMAIL, PASSWORD).await?;

    // Assert
    expect_that!(changed.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(problem_code(&changed), eq("invalid_credentials"));
    expect_that!(signed_in.status, eq(StatusCode::OK));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn without_mail_changing_the_address_is_not_found() -> Result<()> {
    // Arrange
    let app = TestApp::start().await?;
    register(&app, EMAIL).await?;

    // Act
    let changed = change_address(&app, "ada", PASSWORD, "grace@example.test").await?;

    // Assert
    expect_that!(changed.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn changing_the_address_cancels_a_working_reset_link() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, "ada@exmaple.test").await?;
    let reset = app.make_reset_link("ada").await?;

    // Act
    change_address(&app, "ada", PASSWORD, EMAIL).await?;
    let used = app
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{reset}"),
            None,
            Some(json!({ "password": "another long password" })),
        )
        .await?;

    // Assert
    expect_that!(used.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&used), eq("reset_link_cancelled"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_field_the_sign_in_requests_do_not_have_is_refused_and_does_nothing() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    let mut extra = body("grace@example.test");
    extra["remember_me"] = json!(true);
    register(&app, "ada@exmaple.test").await?;
    common::wait_for_mails(dir.path(), 1).await?;

    // Act
    let registered = app
        .send(Method::POST, "/api/v1/auth/register", None, Some(extra))
        .await?;
    let signed_in = app
        .send(
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "login": "ada", "password": PASSWORD, "remember_me": true })),
        )
        .await?;
    let changed = app
        .send(
            Method::POST,
            "/api/v1/auth/confirmation-address",
            None,
            Some(json!({ "login": "ada", "password": PASSWORD, "email": EMAIL, "remember_me": true })),
        )
        .await?;
    let mailed = std::fs::read_dir(dir.path())?.count();
    let grace = register(&app, "grace@example.test").await?;

    // Assert
    expect_that!(registered.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(signed_in.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(changed.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(mailed, eq(1));
    // The refused registration made no account, so the address is still free.
    expect_that!(grace.status, eq(StatusCode::ACCEPTED), "{}", grace.body);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_password_reset_cancels_a_working_link() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    let reset = app.make_reset_link("ada").await?;
    app.send(
        Method::POST,
        &format!("/api/v1/password-resets/{reset}"),
        None,
        Some(json!({ "password": "another long password" })),
    )
    .await?;

    // Act
    let confirmed = confirm(&app, &token).await?;

    // Assert
    expect_that!(confirmed.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&confirmed), eq("confirmation_link_cancelled"));
    expect_that!(confirmed.session_cookie, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_operator_confirming_cancels_a_working_link() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    app.services.confirm_email_by_operator("ada").await?;

    // Act
    let confirmed = confirm(&app, &token).await?;

    // Assert
    expect_that!(confirmed.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&confirmed), eq("confirmation_link_cancelled"));
    expect_that!(confirmed.session_cookie, none());
    Ok(())
}

#[gtest]
#[tokio::test]
async fn turning_the_account_off_and_on_cancels_a_working_link() -> Result<()> {
    // Arrange: Bo is an operator, made on the same database without mail so his account needs no confirming.
    let dir = tempfile::tempdir()?;
    let plain = TestApp::start().await?;
    let (operator, _) = plain.register("bo@example.test").await?;
    plain.services.grant_operator("bo").await?;
    let app = plain.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    let accounts = app
        .send(Method::GET, "/api/v1/operator/accounts", Some(&operator), None)
        .await?;
    let ada_id = accounts.body["accounts"]
        .as_array()
        .context("no accounts")?
        .iter()
        .find(|account| account["email"] == json!(EMAIL))
        .and_then(|account| account["id"].as_str())
        .context("no ada")?
        .to_owned();
    let base = format!("/api/v1/operator/accounts/{ada_id}");
    app.send(Method::POST, &format!("{base}/deactivate"), Some(&operator), None)
        .await?;
    app.send(Method::POST, &format!("{base}/reactivate"), Some(&operator), None)
        .await?;

    // Act
    let confirmed = confirm(&app, &token).await?;

    // Assert
    expect_that!(confirmed.status, eq(StatusCode::CONFLICT));
    expect_that!(problem_code(&confirmed), eq("confirmation_link_cancelled"));
    expect_that!(confirmed.session_cookie, none());
    Ok(())
}

const OTHER_EMAIL: &str = "grace@example.test";

#[gtest]
#[tokio::test]
async fn an_account_that_never_confirmed_is_deleted_once_its_link_has_ended() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    app.clock.advance(domain::Duration::from_hours(24));

    // Act
    let other = register(&app, OTHER_EMAIL).await?;
    let late = confirm(&app, &token).await?;
    let left = (
        app.count_rows("users").await?,
        app.count_rows("teams").await?,
        app.count_rows("heaps").await?,
    );
    let again = register(&app, EMAIL).await?;

    // Assert
    expect_that!(other.status, eq(StatusCode::ACCEPTED), "{}", other.body);
    expect_that!(late.status, eq(StatusCode::NOT_FOUND));
    expect_that!(again.status, eq(StatusCode::ACCEPTED), "{}", again.body);
    // Only the second registration's account is left: the first one's user, team and heap are gone.
    expect_that!(left, eq((1, 1, 1)));
    expect_that!(app.count_rows("users").await?, eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_confirmed_account_stays_when_its_link_has_ended() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    confirm(&app, &token_of_mail(dir.path(), 1).await?).await?;
    app.clock.advance(domain::Duration::from_hours(25));

    // Act
    register(&app, OTHER_EMAIL).await?;
    let signed_in = sign_in(&app, EMAIL, PASSWORD).await?;

    // Assert
    expect_that!(signed_in.status, eq(StatusCode::OK), "{}", signed_in.body);
    expect_that!(app.count_rows("users").await?, eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_account_stays_while_its_link_works() -> Result<()> {
    // Arrange
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let token = token_of_mail(dir.path(), 1).await?;
    app.clock.advance(domain::Duration::from_hours(23));

    // Act
    register(&app, OTHER_EMAIL).await?;
    let confirmed = confirm(&app, &token).await?;

    // Assert
    expect_that!(confirmed.status, eq(StatusCode::OK), "{}", confirmed.body);
    expect_that!(app.count_rows("users").await?, eq(2));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_turned_off_account_stays_when_its_link_has_ended() -> Result<()> {
    // Arrange: Bo is an operator, made on the same database without mail so his account needs no confirming.
    let dir = tempfile::tempdir()?;
    let plain = TestApp::start().await?;
    let (operator, _) = plain.register("bo@example.test").await?;
    plain.services.grant_operator("bo").await?;
    let app = plain.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    let accounts = app
        .send(Method::GET, "/api/v1/operator/accounts", Some(&operator), None)
        .await?;
    let ada_id = accounts.body["accounts"]
        .as_array()
        .context("no accounts")?
        .iter()
        .find(|account| account["email"] == json!(EMAIL))
        .and_then(|account| account["id"].as_str())
        .context("no ada")?
        .to_owned();
    app.send(
        Method::POST,
        &format!("/api/v1/operator/accounts/{ada_id}/deactivate"),
        Some(&operator),
        None,
    )
    .await?;
    app.clock.advance(domain::Duration::from_hours(25));

    // Act
    register(&app, OTHER_EMAIL).await?;

    // Assert: Bo, Ada and Grace.
    expect_that!(app.count_rows("users").await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_account_stays_while_its_reset_link_works() -> Result<()> {
    // Arrange: the reset link, made 30 minutes before the confirmation link ends, works for an hour.
    let dir = tempfile::tempdir()?;
    let app = TestApp::start().await?.with_mail(dir.path())?;
    register(&app, EMAIL).await?;
    app.clock.advance(domain::Duration::from_minutes(23 * 60 + 30));
    let reset = app.make_reset_link("ada").await?;
    app.clock.advance(domain::Duration::from_minutes(40));

    // Act
    register(&app, OTHER_EMAIL).await?;
    let used = app
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{reset}"),
            None,
            Some(json!({ "password": "another long password" })),
        )
        .await?;

    // Assert
    expect_that!(used.status, eq(StatusCode::OK), "{}", used.body);
    expect_that!(app.count_rows("users").await?, eq(2));
    Ok(())
}
