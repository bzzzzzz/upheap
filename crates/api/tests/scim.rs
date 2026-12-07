//! SCIM provisioning against a fake provider: the endpoints, what a push does to the group-managed teams, and what a
//! deactivation ends.

mod common;

use anyhow::{Context, Result};
use axum::http::{Method, StatusCode, header};
use common::oidc::{self, Claims, FakeProvider};
use common::{CSRF, TestApp, TestResponse};
use googletest::prelude::*;
use serde_json::{Value, json};

const TOKEN: &str = "scim-test-token-0123456789abcdef-0123456789";
const USER_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const GROUP_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const PATCH_OP: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

struct Harness {
    provider: FakeProvider,
    /// The server with no provider and no group-managed team, where Ana sets Ops up.
    plain: TestApp,
    /// The same server with the provider and SCIM, and the mapped teams (by default Ops, managed by `engineering`).
    app: TestApp,
    ana: String,
}

async fn harness() -> Result<Harness> {
    harness_with(&[("ops", &["engineering"])]).await
}

/// The harness with one team per slug of `map`, named as the slug is, each managed by the groups it maps to.
async fn harness_with(map: &[(&str, &[&str])]) -> Result<Harness> {
    let provider = FakeProvider::start().await?;
    let plain = TestApp::start().await?;
    let (ana, _) = plain.register_as("ana@example.test", "Ana").await?;
    for (slug, _) in map {
        let name = format!("{}{}", slug[..1].to_uppercase(), &slug[1..]);
        let created_team = plain
            .send(Method::POST, "/api/v1/teams", Some(&ana), Some(json!({ "name": name })))
            .await?;
        assert_eq!(created_team.status, StatusCode::CREATED, "{}", created_team.body);
    }
    let app = plain.with_scim_groups(provider.settings()?, map, TOKEN).await?;
    Ok(Harness {
        provider,
        plain,
        app,
        ana,
    })
}

/// A request to the SCIM endpoints with the operator's token.
async fn scim(h: &Harness, method: Method, path: &str, body: Option<Value>) -> Result<TestResponse> {
    scim_with(&h.app, method, path, Some(TOKEN), body).await
}

async fn scim_with(
    app: &TestApp,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> Result<TestResponse> {
    let authorization = token.map(|token| format!("Bearer {token}"));
    let mut headers = Vec::new();
    if let Some(authorization) = &authorization {
        headers.push(("authorization", authorization.as_str()));
    }
    app.send_with(method, path, None, body, &headers).await
}

fn id_of(response: &TestResponse) -> Result<String> {
    Ok(response.body["id"].as_str().context("no id")?.to_owned())
}

/// Pushes a user and returns its SCIM id.
async fn push_user(h: &Harness, user_name: &str, external_id: Option<&str>, active: bool) -> Result<String> {
    let mut body = json!({ "schemas": [USER_SCHEMA], "userName": user_name, "active": active });
    if let Some(external_id) = external_id {
        body["externalId"] = json!(external_id);
    }
    let created = scim(h, Method::POST, "/scim/v2/Users", Some(body)).await?;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    id_of(&created)
}

/// Pushes a group with these members and returns its SCIM id.
async fn push_group(h: &Harness, display_name: &str, members: &[&str]) -> Result<String> {
    let members: Vec<Value> = members.iter().map(|id| json!({ "value": id })).collect();
    let created = scim(
        h,
        Method::POST,
        "/scim/v2/Groups",
        Some(json!({ "schemas": [GROUP_SCHEMA], "displayName": display_name, "members": members })),
    )
    .await?;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    id_of(&created)
}

async fn patch(h: &Harness, path: &str, operations: Value) -> Result<TestResponse> {
    scim(
        h,
        Method::PATCH,
        path,
        Some(json!({ "schemas": [PATCH_OP], "Operations": operations })),
    )
    .await
}

fn sam() -> Claims {
    Claims::verified("subject-sam", "sam@example.test", "Sam Doe").with_claim("groups", json!([]))
}

/// Starts a sign-in at the provider and returns the callback's answer after it vouched for `claims`, and the state.
async fn sign_in(h: &Harness, claims: Claims) -> Result<(TestResponse, String)> {
    let (code, state) = start_sign_in(h, claims).await?;
    let answered = callback(h, &code, &state).await?;
    Ok((answered, state))
}

/// Starts a sign-in at the provider and returns the code it gave for `claims`, and the state.
async fn start_sign_in(h: &Harness, claims: Claims) -> Result<(String, String)> {
    let start = h
        .app
        .send_with(Method::GET, "/api/v1/auth/oidc/start", None, None, &[])
        .await?;
    let location = start.headers.get(header::LOCATION).context("no Location")?.to_str()?;
    let request = oidc::parse_authorization(location)?;
    let code = h.provider.code_for(&request, claims);
    Ok((code, request.state))
}

/// The provider's redirect back to the callback with `code` and `state`, from the browser that started the sign-in.
async fn callback(h: &Harness, code: &str, state: &str) -> Result<TestResponse> {
    h.app
        .send_with(
            Method::GET,
            &format!("/api/v1/auth/oidc/callback?code={code}&state={state}"),
            None,
            None,
            &[("cookie", &format!("upheap_oidc={state}"))],
        )
        .await
}

/// Sam's first sign-in through the username step. Returns their session.
async fn first_sign_in(h: &Harness, claims: Claims) -> Result<String> {
    first_sign_in_as(h, claims, "sam").await
}

/// A first sign-in through the username step, registering `username`. Returns their session.
async fn first_sign_in_as(h: &Harness, claims: Claims, username: &str) -> Result<String> {
    let (_, state) = sign_in(h, claims).await?;
    let registered = register(h, &state, username).await?;
    assert_eq!(registered.status, StatusCode::CREATED, "{}", registered.body);
    registered.session_cookie.context("no session cookie")
}

/// The username step of the sign-in `state` names, from the browser that started it, registering `username`.
async fn register(h: &Harness, state: &str, username: &str) -> Result<TestResponse> {
    h.app
        .send_with(
            Method::POST,
            "/api/v1/auth/oidc/register",
            None,
            Some(json!({ "username": username })),
            &[CSRF, ("cookie", &format!("upheap_oidc={state}"))],
        )
        .await
}

async fn me(app: &TestApp, session: &str) -> Result<TestResponse> {
    app.send(Method::GET, "/api/v1/me", Some(session), None).await
}

fn in_team(me: &TestResponse, slug: &str) -> bool {
    me.body["teams"]
        .as_array()
        .is_some_and(|teams| teams.iter().any(|team| team["slug"] == slug))
}

fn in_ops(me: &TestResponse) -> bool {
    in_team(me, "ops")
}

fn user_id_of(me: &TestResponse) -> Result<String> {
    Ok(me.body["user"]["id"].as_str().context("no user id")?.to_owned())
}

#[gtest]
#[tokio::test]
async fn a_request_without_the_operators_token_is_refused_in_scim_format() -> Result<()> {
    let h = harness().await?;

    let none = scim_with(&h.app, Method::GET, "/scim/v2/Users", None, None).await?;
    let wrong = scim_with(&h.app, Method::GET, "/scim/v2/Users", Some("not-the-token"), None).await?;
    let config = scim_with(
        &h.app,
        Method::GET,
        "/scim/v2/ServiceProviderConfig",
        Some("nope"),
        None,
    )
    .await?;

    for refused in [&none, &wrong, &config] {
        expect_that!(refused.status, eq(StatusCode::UNAUTHORIZED));
        expect_that!(
            refused.body,
            eq(&json!({
                "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
                "status": "401",
                "detail": "the bearer token is missing or wrong",
            }))
        );
        expect_that!(
            refused
                .headers
                .get(header::WWW_AUTHENTICATE)
                .map(|v| v.to_str().unwrap_or_default()),
            some(eq("Bearer"))
        );
        expect_that!(
            refused
                .headers
                .get(header::CONTENT_TYPE)
                .map(|v| v.to_str().unwrap_or_default()),
            some(eq("application/scim+json"))
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_routes_are_absent_without_a_token_and_the_token_is_no_api_credential() -> Result<()> {
    let h = harness().await?;

    let absent = scim_with(&h.plain, Method::GET, "/scim/v2/Users", Some(TOKEN), None).await?;
    let api = h.app.send_bearer(Method::GET, "/api/v1/me", TOKEN, None).await?;

    expect_that!(absent.status, eq(StatusCode::NOT_FOUND));
    expect_that!(absent.body, eq(&Value::Null));
    expect_that!(api.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_service_provider_config_says_what_is_supported() -> Result<()> {
    let h = harness().await?;

    let config = scim(&h, Method::GET, "/scim/v2/ServiceProviderConfig", None).await?;

    expect_that!(config.status, eq(StatusCode::OK));
    expect_that!(config.body["patch"]["supported"], eq(&json!(true)));
    expect_that!(config.body["bulk"]["supported"], eq(&json!(false)));
    expect_that!(config.body["filter"]["maxResults"], eq(&json!(100)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_user_is_created_read_replaced_patched_and_deleted() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let created = scim(
        &h,
        Method::POST,
        "/scim/v2/Users",
        Some(json!({
            "schemas": [USER_SCHEMA],
            "userName": "sam@example.test",
            "externalId": "subject-sam",
            "name": { "givenName": "Sam" },
            "password": "never stored",
            "id": "ignored",
            "meta": { "resourceType": "Nope" },
        })),
    )
    .await?;
    let id = id_of(&created)?;
    let url = format!("/scim/v2/Users/{id}");

    // Act
    let read = scim(&h, Method::GET, &url, None).await?;
    let replaced = scim(
        &h,
        Method::PUT,
        &url,
        Some(json!({ "userName": "sam@example.test", "externalId": "subject-sam", "title": "Dev", "active": true })),
    )
    .await?;
    let patched = patch(&h, &url, json!([{ "op": "replace", "value": { "active": false } }])).await?;
    let deleted = scim(&h, Method::DELETE, &url, None).await?;
    let gone = scim(&h, Method::GET, &url, None).await?;

    // Assert
    expect_that!(created.status, eq(StatusCode::CREATED));
    expect_that!(
        created
            .headers
            .get(header::LOCATION)
            .map(|v| v.to_str().unwrap_or_default()),
        some(eq(format!("{}{url}", oidc::APP_URL).as_str()))
    );
    expect_that!(created.body["schemas"], eq(&json!([USER_SCHEMA])));
    expect_that!(created.body["active"], eq(&json!(true)));
    expect_that!(created.body["name"], eq(&json!({ "givenName": "Sam" })));
    expect_that!(created.body.get("password"), none());
    expect_that!(created.body["meta"]["resourceType"], eq(&json!("User")));
    expect_that!(
        created.body["meta"]["location"],
        eq(&json!(format!("{}{url}", oidc::APP_URL)))
    );
    expect_that!(read.body, eq(&created.body));
    expect_that!(replaced.status, eq(StatusCode::OK));
    expect_that!(replaced.body["title"], eq(&json!("Dev")));
    expect_that!(replaced.body.get("name"), none());
    expect_that!(patched.status, eq(StatusCode::OK));
    expect_that!(patched.body["active"], eq(&json!(false)));
    expect_that!(patched.body["title"], eq(&json!("Dev")));
    expect_that!(deleted.status, eq(StatusCode::NO_CONTENT));
    expect_that!(gone.status, eq(StatusCode::NOT_FOUND));
    expect_that!(gone.body["status"], eq(&json!("404")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_taken_user_name_is_a_uniqueness_conflict_and_a_bad_body_is_refused() -> Result<()> {
    let h = harness().await?;
    push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;

    let taken = scim(
        &h,
        Method::POST,
        "/scim/v2/Users",
        Some(json!({ "userName": "sam@example.test" })),
    )
    .await?;
    let same_external = scim(
        &h,
        Method::POST,
        "/scim/v2/Users",
        Some(json!({ "userName": "other@example.test", "externalId": "subject-sam" })),
    )
    .await?;
    let no_name = scim(&h, Method::POST, "/scim/v2/Users", Some(json!({ "externalId": "x" }))).await?;
    let not_json = h
        .app
        .send_with(
            Method::POST,
            "/scim/v2/Users",
            None,
            None,
            &[
                ("authorization", &format!("Bearer {TOKEN}")),
                ("content-type", "application/scim+json"),
            ],
        )
        .await?;
    let bad_id = scim(&h, Method::GET, "/scim/v2/Users/not-an-id", None).await?;

    expect_that!(taken.status, eq(StatusCode::CONFLICT));
    expect_that!(taken.body["scimType"], eq(&json!("uniqueness")));
    expect_that!(taken.body["status"], eq(&json!("409")));
    expect_that!(same_external.status, eq(StatusCode::CREATED));
    expect_that!(no_name.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(no_name.body["scimType"], eq(&json!("invalidValue")));
    expect_that!(not_json.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(not_json.body["scimType"], eq(&json!("invalidSyntax")));
    expect_that!(bad_id.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn users_are_listed_in_pages_and_filtered() -> Result<()> {
    // Arrange
    let h = harness().await?;
    for n in 1..=3 {
        h.app.clock.advance(domain::Duration::from_millis(1000));
        push_user(
            &h,
            &format!("user{n}@example.test"),
            Some(&format!("subject-{n}")),
            true,
        )
        .await?;
    }

    // Act
    let all = scim(&h, Method::GET, "/scim/v2/Users", None).await?;
    let second = scim(&h, Method::GET, "/scim/v2/Users?startIndex=2&count=1", None).await?;
    let clamped = scim(&h, Method::GET, "/scim/v2/Users?startIndex=-4&count=-1", None).await?;
    let by_name = scim(
        &h,
        Method::GET,
        "/scim/v2/Users?filter=USERNAME%20EQ%20%22user3%40example.test%22",
        None,
    )
    .await?;
    let by_external = scim(
        &h,
        Method::GET,
        "/scim/v2/Users?filter=externalId%20eq%20%22subject-2%22",
        None,
    )
    .await?;
    let nobody = scim(
        &h,
        Method::GET,
        "/scim/v2/Users?filter=userName%20eq%20%22nobody%22",
        None,
    )
    .await?;
    let bad = scim(
        &h,
        Method::GET,
        "/scim/v2/Users?filter=userName%20co%20%22user%22",
        None,
    )
    .await?;
    let names = |response: &TestResponse| -> Vec<String> {
        response.body["Resources"]
            .as_array()
            .map(|all| {
                all.iter()
                    .filter_map(|r| r["userName"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };

    // Assert
    expect_that!(
        all.body["schemas"],
        eq(&json!(["urn:ietf:params:scim:api:messages:2.0:ListResponse"]))
    );
    expect_that!(all.body["totalResults"], eq(&json!(3)));
    expect_that!(all.body["startIndex"], eq(&json!(1)));
    expect_that!(
        names(&all),
        elements_are![
            eq("user1@example.test"),
            eq("user2@example.test"),
            eq("user3@example.test")
        ]
    );
    expect_that!(names(&second), elements_are![eq("user2@example.test")]);
    expect_that!(second.body["totalResults"], eq(&json!(3)));
    expect_that!(second.body["itemsPerPage"], eq(&json!(1)));
    expect_that!(second.body["startIndex"], eq(&json!(2)));
    expect_that!(names(&clamped), is_empty());
    expect_that!(clamped.body["startIndex"], eq(&json!(1)));
    expect_that!(clamped.body["totalResults"], eq(&json!(3)));
    expect_that!(names(&by_name), elements_are![eq("user3@example.test")]);
    expect_that!(names(&by_external), elements_are![eq("user2@example.test")]);
    expect_that!(nobody.body["totalResults"], eq(&json!(0)));
    expect_that!(bad.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(bad.body["scimType"], eq(&json!("invalidFilter")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_group_keeps_its_members_and_refuses_one_that_is_no_user() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let ana = push_user(&h, "ana@example.test", None, true).await?;
    let blair = push_user(&h, "blair@example.test", None, true).await?;
    let group = push_group(&h, "eng", &[&ana]).await?;
    let url = format!("/scim/v2/Groups/{group}");

    // Act
    let unknown = scim(
        &h,
        Method::POST,
        "/scim/v2/Groups",
        Some(json!({ "displayName": "other", "members": [{ "value": "00000000-0000-0000-0000-000000000000" }] })),
    )
    .await?;
    let taken = scim(
        &h,
        Method::POST,
        "/scim/v2/Groups",
        Some(json!({ "displayName": "eng" })),
    )
    .await?;
    let added = patch(
        &h,
        &url,
        json!([{ "op": "add", "path": "members", "value": [{ "value": blair }] }]),
    )
    .await?;
    let removed = patch(
        &h,
        &url,
        json!([{ "op": "remove", "path": format!("members[value eq \"{ana}\"]") }]),
    )
    .await?;
    let renamed = patch(
        &h,
        &url,
        json!([{ "op": "replace", "path": "displayName", "value": "engineers" }]),
    )
    .await?;
    let replaced = scim(
        &h,
        Method::PUT,
        &url,
        Some(json!({ "displayName": "engineers", "externalId": "g-1" })),
    )
    .await?;
    let by_name = scim(
        &h,
        Method::GET,
        "/scim/v2/Groups?filter=displayName%20eq%20%22engineers%22",
        None,
    )
    .await?;
    let by_external = scim(
        &h,
        Method::GET,
        "/scim/v2/Groups?filter=externalId%20eq%20%22g-1%22",
        None,
    )
    .await?;
    let deleted = scim(&h, Method::DELETE, &url, None).await?;
    let gone = scim(&h, Method::GET, &url, None).await?;

    // Assert
    expect_that!(unknown.status, eq(StatusCode::BAD_REQUEST));
    expect_that!(unknown.body["scimType"], eq(&json!("invalidValue")));
    expect_that!(taken.status, eq(StatusCode::CONFLICT));
    expect_that!(taken.body["scimType"], eq(&json!("uniqueness")));
    expect_that!(
        added.body["members"],
        eq(&json!([{ "value": ana }, { "value": blair }]))
    );
    expect_that!(removed.body["members"], eq(&json!([{ "value": blair }])));
    expect_that!(renamed.body["displayName"], eq(&json!("engineers")));
    expect_that!(renamed.body["schemas"], eq(&json!([GROUP_SCHEMA])));
    expect_that!(replaced.body["members"], eq(&json!([])));
    expect_that!(by_name.body["totalResults"], eq(&json!(1)));
    expect_that!(by_external.body["Resources"][0]["id"], eq(&json!(group)));
    expect_that!(deleted.status, eq(StatusCode::NO_CONTENT));
    expect_that!(gone.status, eq(StatusCode::NOT_FOUND));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_group_push_adds_and_removes_a_linked_member_with_audit_entries() -> Result<()> {
    // Arrange: Sam signed in with no groups, so is in no team.
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let group = push_group(&h, "unrelated", &[&scim_sam]).await?;
    let url = format!("/scim/v2/Groups/{group}");
    let before = in_ops(&me(&h.app, &session).await?);

    // Act: the group is renamed to a mapped name, then Sam is taken out of it.
    patch(
        &h,
        &url,
        json!([{ "op": "replace", "path": "displayName", "value": "engineering" }]),
    )
    .await?;
    let joined = in_ops(&me(&h.app, &session).await?);
    patch(
        &h,
        &url,
        json!([{ "op": "remove", "path": format!("members[value eq \"{scim_sam}\"]") }]),
    )
    .await?;
    let left = in_ops(&me(&h.app, &session).await?);

    // Assert
    expect_that!(before, eq(false));
    expect_that!(joined, eq(true));
    expect_that!(left, eq(false));
    let entries = h.app.audit_entries(&user_id).await?;
    let actions: Vec<_> = entries
        .iter()
        .filter(|(action, _)| action.starts_with("group_member_"))
        .map(|(action, diff)| (action.as_str(), diff.clone()))
        .collect();
    expect_that!(
        actions,
        elements_are![
            eq(&(
                "group_member_added",
                json!({ "groups": ["engineering"], "by": "provider_groups" })
            )),
            eq(&(
                "group_member_removed",
                json!({ "role": "member", "groups": ["engineering"], "by": "provider_groups" })
            )),
        ]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_group_matches_by_its_external_id_and_unmapped_groups_and_unlinked_people_change_nothing() -> Result<()> {
    // Arrange: Ops is managed by `engineering` and `sre`.
    let h = harness_with(&[("ops", &["engineering", "sre"])]).await?;
    let session = first_sign_in(&h, sam()).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let stranger = push_user(&h, "stranger@example.test", Some("subject-stranger"), true).await?;
    let no_external = push_user(&h, "nobody@example.test", None, true).await?;
    let team_members = h.app.count_rows("team_members").await?;

    // Act
    push_group(&h, "unrelated", &[&scim_sam]).await?;
    push_group(&h, "engineering", &[&stranger, &no_external]).await?;
    let in_unmapped = in_ops(&me(&h.app, &session).await?);
    let by_external = scim(
        &h,
        Method::POST,
        "/scim/v2/Groups",
        Some(json!({ "displayName": "Site reliability", "externalId": "sre", "members": [{ "value": scim_sam }] })),
    )
    .await?;
    let in_external = in_ops(&me(&h.app, &session).await?);

    // Assert
    expect_that!(in_unmapped, eq(false));
    expect_that!(h.app.count_rows("team_members").await?, eq(team_members + 1));
    expect_that!(by_external.status, eq(StatusCode::CREATED));
    expect_that!(in_external, eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deactivating_a_linked_person_ends_their_teams_and_sign_ins_and_refuses_new_ones() -> Result<()> {
    // Arrange: Sam has a password, set while the server had no provider, and is in Ops through a pushed group, with a session, a CLI sign-in and a
    // personal token.
    let h = harness().await?;
    first_sign_in(&h, sam()).await?;
    let without_provider = h.app.with_registration_closed();
    let link = without_provider.make_reset_link("sam").await?;
    let set_password = without_provider
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{link}"),
            None,
            Some(json!({ "password": "sam has a long password" })),
        )
        .await?;
    assert_eq!(set_password.status, StatusCode::OK, "{}", set_password.body);
    let session = set_password.session_cookie.context("no session")?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    push_group(&h, "engineering", &[&scim_sam]).await?;
    let secret = h.app.make_personal_token(&session, "ci", None).await?.body["secret"]
        .as_str()
        .context("no secret")?
        .to_owned();
    let (access, _) = h.app.sign_in_cli(&session).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    assert!(in_ops(&me(&h.app, &session).await?));

    // Act
    let deactivated = patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;
    let again = patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "path": "active", "value": false }]),
    )
    .await?;

    // Assert: out of the team, every sign-in ended.
    expect_that!(deactivated.status, eq(StatusCode::OK));
    expect_that!(again.status, eq(StatusCode::OK));
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(
        h.app
            .send_bearer(Method::GET, "/api/v1/me", &secret, None)
            .await?
            .status,
        eq(StatusCode::UNAUTHORIZED)
    );
    expect_that!(
        h.app
            .send_bearer(Method::GET, "/api/v1/me", &access, None)
            .await?
            .status,
        eq(StatusCode::UNAUTHORIZED)
    );
    let removed: Vec<_> = h
        .app
        .audit_entries(&user_id)
        .await?
        .into_iter()
        .filter(|(action, _)| action == "group_member_removed")
        .collect();
    expect_that!(removed, len(eq(1)));
    // The first turn-off is recorded once, with what it ended; the repeated one adds nothing.
    let provider_actions = |entries: Vec<(String, Value)>, action: &str| -> Vec<Value> {
        entries
            .into_iter()
            .filter(|(a, _)| a == action)
            .map(|(_, diff)| diff)
            .collect()
    };
    let deactivations = provider_actions(h.app.audit_entries(&user_id).await?, "account_deactivated");
    expect_that!(deactivations, elements_are![eq(&json!({ "ended_sign_ins": 3 }))]);

    // A provider sign-in is sent back to the sign-in page, told why, with no session, and so is a password reset
    // refused, which then changes nothing.
    let (refused, _) = sign_in(&h, sam()).await?;
    expect_that!(refused.status, eq(StatusCode::SEE_OTHER));
    expect_that!(
        refused
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        some(eq(&format!(
            "{}/login?sign_in_error=account_deactivated",
            oidc::APP_URL
        )))
    );
    expect_that!(refused.session_cookie, none());
    let state_cookies: Vec<_> = refused
        .headers
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .filter(|value| value.starts_with("upheap_oidc="))
        .collect();
    expect_that!(state_cookies, elements_are![contains_substring("Max-Age=0")]);
    let link = h.app.with_registration_closed().make_reset_link("sam").await?;
    let reset = h
        .app
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{link}"),
            None,
            Some(json!({ "password": "another long password" })),
        )
        .await?;
    expect_that!(reset.status, eq(StatusCode::CONFLICT));
    expect_that!(reset.body["code"], eq(&json!("account_provider_managed")));
    expect_that!(reset.session_cookie, none());
    let password_sign_in = h
        .app
        .send(
            Method::POST,
            "/api/v1/auth/login",
            None,
            Some(json!({ "login": "sam", "password": "sam has a long password" })),
        )
        .await?;
    expect_that!(password_sign_in.status, eq(StatusCode::FORBIDDEN));
    expect_that!(password_sign_in.body["code"], eq(&json!("account_deactivated")));

    // Reactivated, the provider sign-in works and the groups come back.
    patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "value": { "active": true } }]),
    )
    .await?;
    let (back, _) = sign_in(&h, sam()).await?;
    expect_that!(back.status, eq(StatusCode::SEE_OTHER));
    let session = back.session_cookie.context("no session")?;
    expect_that!(in_ops(&me(&h.app, &session).await?), eq(true));
    let reactivations = provider_actions(h.app.audit_entries(&user_id).await?, "account_reactivated");
    expect_that!(reactivations, elements_are![eq(&json!({}))]);
    let history = h
        .app
        .send(Method::GET, "/api/v1/me/history", Some(&session), None)
        .await?;
    let descriptions: Vec<&str> = history.body["entries"]
        .as_array()
        .context("no entries")?
        .iter()
        .filter_map(|entry| entry["description"].as_str())
        .filter(|text| text.contains("sign-in provider"))
        .collect();
    expect_that!(
        descriptions,
        eq(&vec![
            "Turned back on by your sign-in provider.",
            "Turned off by your sign-in provider. 3 sign-ins ended."
        ])
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deleting_a_linked_person_takes_them_out_of_their_teams_and_ends_their_sign_ins() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    push_group(&h, "engineering", &[&scim_sam]).await?;
    assert!(in_ops(&me(&h.app, &session).await?));
    let other = h.plain.register_as("blair@example.test", "Blair").await?.0;

    // Act
    let deleted = scim(&h, Method::DELETE, &format!("/scim/v2/Users/{scim_sam}"), None).await?;

    // Assert
    expect_that!(deleted.status, eq(StatusCode::NO_CONTENT));
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(me(&h.app, &other).await?.status, eq(StatusCode::OK));
    let (again, _) = sign_in(&h, sam()).await?;
    expect_that!(again.status, eq(StatusCode::SEE_OTHER));
    let session = again.session_cookie.context("no session")?;
    expect_that!(in_ops(&me(&h.app, &session).await?), eq(false));
    expect_that!(h.app.count_rows("scim_group_members").await?, eq(0));
    // The delete turned the person off, so the history says so.
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    let actions = provider_entries(&h, &user_id).await?;
    expect_that!(actions, elements_are![eq("account_deactivated")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deleting_the_last_record_of_a_person_already_off_records_nothing_more() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "path": "active", "value": false }]),
    )
    .await?;

    // Act
    scim(&h, Method::DELETE, &format!("/scim/v2/Users/{scim_sam}"), None).await?;

    // Assert
    let actions = provider_entries(&h, &user_id).await?;
    expect_that!(actions, elements_are![eq("account_deactivated")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_sign_in_takes_its_groups_from_the_pushed_record_and_a_person_pushed_first_gets_their_teams() -> Result<()> {
    // Arrange: Sam is pushed into `engineering` before they ever sign in.
    let h = harness().await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let group = push_group(&h, "engineering", &[&scim_sam]).await?;

    // Act: the token says no groups at all.
    let session = first_sign_in(&h, sam()).await?;
    let joined = in_ops(&me(&h.app, &session).await?);

    // The provider then takes Sam out of the group, but a token minted before still lists it.
    scim(
        &h,
        Method::PATCH,
        &format!("/scim/v2/Groups/{group}"),
        Some(json!({ "Operations": [{ "op": "remove", "path": "members" }] })),
    )
    .await?;
    let stale =
        Claims::verified("subject-sam", "sam@example.test", "Sam Doe").with_claim("groups", json!(["engineering"]));
    let (answered, _) = sign_in(&h, stale).await?;
    let session = answered.session_cookie.context("no session")?;

    // Assert
    expect_that!(joined, eq(true));
    expect_that!(in_ops(&me(&h.app, &session).await?), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_person_registered_under_sub_is_moved_to_the_subject_claim_so_a_push_by_it_applies_at_the_sign_in()
-> Result<()> {
    // Arrange: Sam registers while identities are keyed on `sub`.
    let h = harness().await?;
    first_sign_in(&h, sam()).await?;
    // The server then keys identities on `oid`, and the provider pushes Sam by it into `engineering`.
    let app = h
        .plain
        .with_scim_groups(
            h.provider.settings()?.with_subject_claim("oid"),
            &[("ops", &["engineering"])],
            TOKEN,
        )
        .await?;
    let h = Harness { app, ..h };
    let scim_sam = push_user(&h, "sam@example.test", Some("oid-sam"), true).await?;
    push_group(&h, "engineering", &[&scim_sam]).await?;

    // Act: Sam signs in, the token saying no groups at all.
    let (answered, _) = sign_in(&h, sam().with_claim("oid", json!("oid-sam"))).await?;
    let session = answered.session_cookie.context("no session")?;

    // Assert
    expect_that!(in_ops(&me(&h.app, &session).await?), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_deactivated_person_registered_under_sub_is_moved_and_ended_at_the_refused_sign_in() -> Result<()> {
    // Arrange: Sam registers while identities are keyed on `sub`, and keeps a session.
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    // The server then keys identities on `oid`, and the provider pushes Sam by it, inactive.
    let app = h
        .plain
        .with_scim_groups(
            h.provider.settings()?.with_subject_claim("oid"),
            &[("ops", &["engineering"])],
            TOKEN,
        )
        .await?;
    let h = Harness { app, ..h };
    push_user(&h, "sam@example.test", Some("oid-sam"), false).await?;

    // Act
    let (refused, _) = sign_in(&h, sam().with_claim("oid", json!("oid-sam"))).await?;

    // Assert: the sign-in is refused, and the earlier session is ended and the turn-off recorded.
    expect_that!(
        refused
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        some(eq(&format!(
            "{}/login?sign_in_error=account_deactivated",
            oidc::APP_URL
        )))
    );
    expect_that!(refused.session_cookie, none());
    expect_that!(me(&h.app, &session).await?.status, eq(StatusCode::UNAUTHORIZED));
    let actions = provider_entries(&h, &user_id).await?;
    expect_that!(actions, elements_are![eq("account_deactivated")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deactivating_a_person_with_no_linked_account_changes_nothing_in_upheap() -> Result<()> {
    // Arrange: Ana has a local account, no provider identity, and the same address the provider has for her.
    let h = harness().await?;
    let scim_ana = push_user(&h, "ana@example.test", Some("subject-ana"), true).await?;

    // Act
    let deactivated = patch(
        &h,
        &format!("/scim/v2/Users/{scim_ana}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;

    // Assert
    expect_that!(deactivated.status, eq(StatusCode::OK));
    let ana = me(&h.app, &h.ana).await?;
    expect_that!(ana.status, eq(StatusCode::OK));
    expect_that!(in_ops(&ana), eq(true));
    Ok(())
}

fn engineering_claims() -> Claims {
    Claims::verified("subject-sam", "sam@example.test", "Sam Doe").with_claim("groups", json!(["engineering"]))
}

#[gtest]
#[tokio::test]
async fn groups_are_left_alone_until_a_mapped_group_has_been_pushed() -> Result<()> {
    // Arrange: Sam is in Ops through the token's groups.
    let h = harness().await?;
    let session = first_sign_in(&h, engineering_claims()).await?;
    assert!(in_ops(&me(&h.app, &session).await?));
    let blair = h.plain.register_as("blair@example.test", "Blair").await?.0;

    // Act: Sam is pushed with no groups, an unmapped group is pushed, and Sam signs in again.
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let after_user = in_ops(&me(&h.app, &session).await?);
    push_group(&h, "unrelated", &[&scim_sam]).await?;
    let after_unmapped = in_ops(&me(&h.app, &session).await?);
    let (again, _) = sign_in(&h, engineering_claims()).await?;
    let session = again.session_cookie.context("no session")?;
    let after_sign_in = in_ops(&me(&h.app, &session).await?);
    // The mapped group is then pushed without Sam.
    let other = push_user(&h, "other@example.test", Some("subject-other"), true).await?;
    push_group(&h, "engineering", &[&other]).await?;
    let after_mapped = in_ops(&me(&h.app, &session).await?);

    // Assert
    expect_that!(after_user, eq(true));
    expect_that!(after_unmapped, eq(true));
    expect_that!(after_sign_in, eq(true));
    expect_that!(after_mapped, eq(false));
    expect_that!(me(&h.app, &blair).await?.status, eq(StatusCode::OK));
    Ok(())
}

/// The provider's account entries about the user, oldest first.
async fn provider_entries(h: &Harness, user_id: &str) -> Result<Vec<String>> {
    Ok(h.app
        .audit_entries(user_id)
        .await?
        .into_iter()
        .map(|(action, _)| action)
        .filter(|action| action.starts_with("account_"))
        .collect())
}

#[gtest]
#[tokio::test]
async fn records_sharing_an_external_id_are_one_person_inactive_only_when_all_are() -> Result<()> {
    // Arrange: two records for Sam, one inactive, the active one in a mapped group.
    let h = harness().await?;
    let first = push_user(&h, "sam@example.test", Some("subject-sam"), false).await?;
    let second = push_user(&h, "sam2@example.test", Some("subject-sam"), true).await?;
    push_group(&h, "engineering", &[&second]).await?;

    // Act: Sam signs in with a token that lists no groups.
    let session = first_sign_in(&h, sam()).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    let signed_in = in_ops(&me(&h.app, &session).await?);
    // The inactive record is written again: Sam is still active through the other.
    patch(
        &h,
        &format!("/scim/v2/Users/{first}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;
    let still_in = in_ops(&me(&h.app, &session).await?);
    let turned_off_then = provider_entries(&h, &user_id).await?;
    // The active one is deactivated too.
    patch(
        &h,
        &format!("/scim/v2/Users/{second}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;
    let ended = me(&h.app, &session).await?;
    let turned_off_after = provider_entries(&h, &user_id).await?;
    let (refused, _) = sign_in(&h, sam()).await?;

    // Assert
    expect_that!(signed_in, eq(true));
    expect_that!(still_in, eq(true));
    expect_that!(turned_off_then, len(eq(0)));
    expect_that!(turned_off_after, elements_are![eq("account_deactivated")]);
    expect_that!(ended.status, eq(StatusCode::UNAUTHORIZED));
    expect_that!(refused.status, eq(StatusCode::SEE_OTHER));
    expect_that!(
        refused
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        some(ends_with("sign_in_error=account_deactivated"))
    );
    Ok(())
}

// The race below runs for real on MySQL and Postgres. In-memory SQLite has one connection, so there the two requests
// take turns, which is the order the race must end in. The assertions hold whichever side goes first.

#[gtest]
#[tokio::test]
async fn two_deactivations_at_once_of_a_persons_last_two_records_end_their_sign_ins_and_record_one_turn_off()
-> Result<()> {
    // Arrange: no group-managed team, so no mapped team's lock puts the two writes in turn.
    let h = harness_with(&[]).await?;
    // A race may go either way, so it is run a few times, once per person.
    for round in 0..5 {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let first = push_user(&h, &email, Some(&subject), true).await?;
        let second = push_user(&h, &format!("person{round}-2@example.test"), Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let session = first_sign_in_as(&h, claims, &format!("person{round}")).await?;
        let user_id = user_id_of(&me(&h.app, &session).await?)?;
        let off = json!([{ "op": "replace", "value": { "active": false } }]);

        // Act
        let (first, second) = (format!("/scim/v2/Users/{first}"), format!("/scim/v2/Users/{second}"));
        let (one, other) = tokio::join!(patch(&h, &first, off.clone()), patch(&h, &second, off.clone()));
        let (one, other) = (one?, other?);
        let ended = me(&h.app, &session).await?;
        let turned_off = provider_entries(&h, &user_id).await?;

        // Assert
        expect_that!(one.status, eq(StatusCode::OK), "{}", one.body);
        expect_that!(other.status, eq(StatusCode::OK), "{}", other.body);
        expect_that!(ended.status, eq(StatusCode::UNAUTHORIZED), "round {round}");
        expect_that!(turned_off, elements_are![eq("account_deactivated")], "round {round}");
    }
    Ok(())
}

/// How many times a sign-in races a deactivation. Only MySQL and Postgres race; in-memory SQLite has one connection,
/// so there the two take turns.
const ROUNDS: u32 = 50;

/// Runs `sign_in` and `deactivate` at once, one of them started a little later. Over the rounds the delay moves from
/// the sign-in to the deactivation, so the deactivation lands at each point of the sign-in's work rather than always
/// at the same one.
async fn race<A: Future, B: Future>(round: u32, sign_in: A, deactivate: B) -> (A::Output, B::Output) {
    let step = std::time::Duration::from_micros(400);
    let (sign_in_waits, deactivation_waits) = if round < ROUNDS / 2 {
        (step * (ROUNDS / 2 - round), std::time::Duration::ZERO)
    } else {
        (std::time::Duration::ZERO, step * (round - ROUNDS / 2))
    };
    tokio::join!(
        async {
            tokio::time::sleep(sign_in_waits).await;
            sign_in.await
        },
        async {
            tokio::time::sleep(deactivation_waits).await;
            deactivate.await
        }
    )
}

#[gtest]
#[tokio::test]
async fn a_provider_sign_in_during_the_deactivation_of_the_last_record_is_refused_or_ended() -> Result<()> {
    // Arrange: no group-managed team, so only the personal team's lock can put the two in turn.
    let h = harness_with(&[]).await?;
    // A race may go either way, so it is run many times, once per person.
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let record = push_user(&h, &email, Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let first = first_sign_in_as(&h, claims.clone(), &format!("person{round}")).await?;
        let user_id = user_id_of(&me(&h.app, &first).await?)?;
        let (code, state) = start_sign_in(&h, claims).await?;
        let off = json!([{ "op": "replace", "value": { "active": false } }]);

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let (signed_in, deactivated) = race(round, callback(&h, &code, &state), patch(&h, &path, off)).await;
        let (signed_in, deactivated) = (signed_in?, deactivated?);
        let left_signed_in = match &signed_in.session_cookie {
            Some(session) => me(&h.app, session).await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(deactivated.status, eq(StatusCode::OK), "{}", deactivated.body);
        expect_that!(signed_in.status, eq(StatusCode::SEE_OTHER), "round {round}");
        expect_that!(left_signed_in, eq(false), "round {round}");
        expect_that!(
            provider_entries(&h, &user_id).await?,
            elements_are![eq("account_deactivated")],
            "round {round}"
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_first_provider_sign_in_during_the_deactivation_of_the_record_is_refused_or_ended() -> Result<()> {
    // Arrange: no group-managed team, so no mapped team's lock puts the two in turn, and the person has no personal
    // team yet whose lock could.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let record = push_user(&h, &email, Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let (_, state) = sign_in(&h, claims).await?;
        let off = json!([{ "op": "replace", "value": { "active": false } }]);

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let username = format!("person{round}");
        let (registered, deactivated) = race(round, register(&h, &state, &username), patch(&h, &path, off)).await;
        let (registered, deactivated) = (registered?, deactivated?);
        let left_signed_in = match &registered.session_cookie {
            Some(session) => me(&h.app, session).await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(deactivated.status, eq(StatusCode::OK), "{}", deactivated.body);
        expect_that!(
            registered.status,
            any![eq(StatusCode::CREATED), eq(StatusCode::FORBIDDEN)],
            "{}",
            registered.body
        );
        expect_that!(left_signed_in, eq(false), "round {round}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_first_provider_sign_in_during_the_creation_of_an_inactive_record_is_refused_or_ended() -> Result<()> {
    // Arrange: no group-managed team, and no record of the person yet whose row the sign-in could lock.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let (_, state) = sign_in(&h, claims).await?;
        let inactive = json!({
            "schemas": [USER_SCHEMA], "userName": email, "externalId": subject, "active": false
        });

        // Act
        let username = format!("person{round}");
        let (registered, created) = race(
            round,
            register(&h, &state, &username),
            scim(&h, Method::POST, "/scim/v2/Users", Some(inactive)),
        )
        .await;
        let (registered, created) = (registered?, created?);
        let left_signed_in = match &registered.session_cookie {
            Some(session) => me(&h.app, session).await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(created.status, eq(StatusCode::CREATED), "{}", created.body);
        expect_that!(
            registered.status,
            any![eq(StatusCode::CREATED), eq(StatusCode::FORBIDDEN)],
            "{}",
            registered.body
        );
        expect_that!(left_signed_in, eq(false), "round {round}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_first_provider_sign_in_while_an_inactive_record_moves_onto_the_person_is_refused_or_ended() -> Result<()> {
    // Arrange: no group-managed team, and the inactive record still names someone else, so the sign-in finds no row
    // of the person to lock.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let record = push_user(&h, &email, Some(&format!("elsewhere-{round}")), false).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let (_, state) = sign_in(&h, claims).await?;
        let moved = json!([{ "op": "replace", "path": "externalId", "value": subject }]);

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let username = format!("person{round}");
        let (registered, patched) = race(round, register(&h, &state, &username), patch(&h, &path, moved)).await;
        let (registered, patched) = (registered?, patched?);
        let left_signed_in = match &registered.session_cookie {
            Some(session) => me(&h.app, session).await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(patched.status, eq(StatusCode::OK), "{}", patched.body);
        expect_that!(
            registered.status,
            any![eq(StatusCode::CREATED), eq(StatusCode::FORBIDDEN)],
            "{}",
            registered.body
        );
        expect_that!(left_signed_in, eq(false), "round {round}");
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_password_sign_in_during_the_deactivation_of_the_last_record_is_refused_or_ended() -> Result<()> {
    // Arrange: no group-managed team, so only the personal team's lock can put the two in turn.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let username = format!("person{round}");
        let record = push_user(&h, &email, Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let first = first_sign_in_as(&h, claims, &username).await?;
        let user_id = user_id_of(&me(&h.app, &first).await?)?;
        let without_provider = h.app.with_registration_closed();
        let link = without_provider.make_reset_link(&username).await?;
        let set_password = without_provider
            .send(
                Method::POST,
                &format!("/api/v1/password-resets/{link}"),
                None,
                Some(json!({ "password": "a long enough password" })),
            )
            .await?;
        assert_eq!(set_password.status, StatusCode::OK, "{}", set_password.body);
        let off = json!([{ "op": "replace", "value": { "active": false } }]);
        let login = json!({ "login": username, "password": "a long enough password" });

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let password_sign_in = h.app.send(Method::POST, "/api/v1/auth/login", None, Some(login));
        let (signed_in, deactivated) = race(round, password_sign_in, patch(&h, &path, off)).await;
        let (signed_in, deactivated) = (signed_in?, deactivated?);
        let left_signed_in = match &signed_in.session_cookie {
            Some(session) => me(&h.app, session).await?.status == StatusCode::OK,
            None => false,
        };

        // Assert
        expect_that!(deactivated.status, eq(StatusCode::OK), "{}", deactivated.body);
        expect_that!(
            signed_in.status,
            any![eq(StatusCode::OK), eq(StatusCode::FORBIDDEN)],
            "{}",
            signed_in.body
        );
        expect_that!(left_signed_in, eq(false), "round {round}");
        expect_that!(
            provider_entries(&h, &user_id).await?,
            elements_are![eq("account_deactivated")],
            "round {round}"
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_cli_code_exchange_during_the_deactivation_of_the_last_record_leaves_no_live_token() -> Result<()> {
    // Arrange: no group-managed team, so only the personal team's lock can put the two in turn.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let record = push_user(&h, &email, Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let session = first_sign_in_as(&h, claims, &format!("person{round}")).await?;
        let user_id = user_id_of(&me(&h.app, &session).await?)?;
        let code = h.app.approve_cli(&session).await?;
        let off = json!([{ "op": "replace", "value": { "active": false } }]);

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let (exchanged, deactivated) = race(round, h.app.exchange_code(&code), patch(&h, &path, off)).await;
        let (exchanged, deactivated) = (exchanged?, deactivated?);
        let access_token_status = match exchanged.body["access_token"].as_str() {
            Some(access) => Some(h.app.send_bearer(Method::GET, "/api/v1/me", access, None).await?.status),
            None => None,
        };

        // Assert
        expect_that!(deactivated.status, eq(StatusCode::OK), "{}", deactivated.body);
        if exchanged.status == StatusCode::OK {
            expect_that!(access_token_status, some(eq(StatusCode::UNAUTHORIZED)), "round {round}");
        } else {
            expect_that!(exchanged.body["error"], eq(&json!("invalid_grant")), "round {round}");
        }
        expect_that!(
            provider_entries(&h, &user_id).await?,
            elements_are![eq("account_deactivated")],
            "round {round}"
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn approving_a_cli_sign_in_during_the_deactivation_of_the_last_record_leaves_no_live_token() -> Result<()> {
    // Arrange: no group-managed team, so only the personal team's lock can put the two in turn.
    let h = harness_with(&[]).await?;
    for round in 0..ROUNDS {
        let subject = format!("subject-{round}");
        let email = format!("person{round}@example.test");
        let record = push_user(&h, &email, Some(&subject), true).await?;
        let claims = Claims::verified(&subject, &email, "Person").with_claim("groups", json!([]));
        let session = first_sign_in_as(&h, claims, &format!("person{round}")).await?;
        let user_id = user_id_of(&me(&h.app, &session).await?)?;
        let off = json!([{ "op": "replace", "value": { "active": false } }]);

        // Act
        let path = format!("/scim/v2/Users/{record}");
        let approval = h.app.send(
            Method::POST,
            "/api/v1/oauth/authorize",
            Some(&session),
            Some(common::cli_authorization()),
        );
        let (approved, deactivated) = race(round, approval, patch(&h, &path, off)).await;
        let (approved, deactivated) = (approved?, deactivated?);
        let exchanged = match approved.body["redirect_to"].as_str() {
            Some(redirect) => {
                let code = redirect
                    .split(['?', '&'])
                    .find_map(|pair| pair.strip_prefix("code="))
                    .context("no code in redirect_to")?;
                Some(h.app.exchange_code(code).await?)
            }
            None => None,
        };

        // Assert
        expect_that!(deactivated.status, eq(StatusCode::OK), "{}", deactivated.body);
        expect_that!(
            approved.status,
            any![eq(StatusCode::OK), eq(StatusCode::UNAUTHORIZED)],
            "{}",
            approved.body
        );
        if approved.status == StatusCode::OK {
            let exchanged = exchanged.context("approved without a redirect_to")?;
            expect_that!(exchanged.body["error"], eq(&json!("invalid_grant")), "round {round}");
        }
        expect_that!(
            provider_entries(&h, &user_id).await?,
            elements_are![eq("account_deactivated")],
            "round {round}"
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deleting_one_of_two_records_keeps_the_person_and_deleting_the_last_ends_them() -> Result<()> {
    // Arrange
    let h = harness().await?;
    let first = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let second = push_user(&h, "sam2@example.test", Some("subject-sam"), true).await?;
    push_group(&h, "engineering", &[&first]).await?;
    let session = first_sign_in(&h, sam()).await?;
    assert!(in_ops(&me(&h.app, &session).await?));

    // Act
    scim(&h, Method::DELETE, &format!("/scim/v2/Users/{second}"), None).await?;
    let after_one = me(&h.app, &session).await?;
    scim(&h, Method::DELETE, &format!("/scim/v2/Users/{first}"), None).await?;
    let after_both = me(&h.app, &session).await?;

    // Assert
    expect_that!(in_ops(&after_one), eq(true));
    expect_that!(after_both.status, eq(StatusCode::UNAUTHORIZED));
    Ok(())
}

/// Eng is managed by the group `engineering` and Ops by `ops`.
async fn two_teams() -> Result<Harness> {
    harness_with(&[("eng", &["engineering"]), ("ops", &["ops"])]).await
}

fn claims_in(subject: &str, email: &str, groups: Value) -> Claims {
    Claims::verified(subject, email, subject).with_claim("groups", groups)
}

#[gtest]
#[tokio::test]
async fn pushing_one_mapped_group_leaves_the_teams_of_the_others_to_the_token() -> Result<()> {
    // Arrange: Sam and Alex signed in with no SCIM records; Alex is in Ops through the token.
    let h = two_teams().await?;
    first_sign_in_as(&h, claims_in("subject-sam", "sam@example.test", json!([])), "sam").await?;
    let alex = first_sign_in_as(
        &h,
        claims_in("subject-alex", "alex@example.test", json!(["ops"])),
        "alex",
    )
    .await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    push_user(&h, "alex@example.test", Some("subject-alex"), true).await?;

    // Act: only `engineering` is pushed, with Sam; then Alex signs in again with the token claiming `ops`.
    push_group(&h, "engineering", &[&scim_sam]).await?;
    let after_push = me(&h.app, &alex).await?;
    let claims = claims_in("subject-alex", "alex@example.test", json!(["ops"]));
    let (again, _) = sign_in(&h, claims).await?;
    let after_sign_in = me(&h.app, &again.session_cookie.context("no session")?).await?;

    // Assert
    expect_that!(in_team(&after_push, "ops"), eq(true));
    expect_that!(in_team(&after_push, "eng"), eq(false));
    expect_that!(in_team(&after_sign_in, "ops"), eq(true));
    let sam = sign_in(&h, claims_in("subject-sam", "sam@example.test", json!([])))
        .await?
        .0;
    let sam = me(&h.app, &sam.session_cookie.context("no session")?).await?;
    expect_that!(in_team(&sam, "eng"), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn pushing_a_groups_team_without_a_member_takes_them_out_and_sign_ins_follow_the_push() -> Result<()> {
    // Arrange: Alex is in Ops through the token, and Sam is pushed.
    let h = two_teams().await?;
    let alex = first_sign_in_as(
        &h,
        claims_in("subject-alex", "alex@example.test", json!(["ops"])),
        "alex",
    )
    .await?;
    push_user(&h, "alex@example.test", Some("subject-alex"), true).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    expect_that!(in_team(&me(&h.app, &alex).await?, "ops"), eq(true));

    // Act: `ops` is pushed without Alex; Alex signs in with a token still claiming `ops`.
    push_group(&h, "ops", &[&scim_sam]).await?;
    let after_push = in_team(&me(&h.app, &alex).await?, "ops");
    let claims = claims_in("subject-alex", "alex@example.test", json!(["ops"]));
    let (again, _) = sign_in(&h, claims).await?;
    let after_sign_in = me(&h.app, &again.session_cookie.context("no session")?).await?;

    // Assert
    expect_that!(after_push, eq(false));
    expect_that!(in_team(&after_sign_in, "ops"), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deleting_the_last_group_of_a_team_takes_its_members_out_and_the_token_decides_again() -> Result<()> {
    // Arrange: Sam is in Ops through the pushed group `engineering`.
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let group = push_group(&h, "engineering", &[&scim_sam]).await?;
    expect_that!(in_ops(&me(&h.app, &session).await?), eq(true));

    // Act
    let deleted = scim(&h, Method::DELETE, &format!("/scim/v2/Groups/{group}"), None).await?;
    let after_delete = in_ops(&me(&h.app, &session).await?);
    let (again, _) = sign_in(&h, engineering_claims()).await?;
    let after_sign_in = in_ops(&me(&h.app, &again.session_cookie.context("no session")?).await?);

    // Assert
    expect_that!(deleted.status, eq(StatusCode::NO_CONTENT));
    expect_that!(after_delete, eq(false));
    expect_that!(after_sign_in, eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_team_of_two_groups_follows_the_token_until_both_are_pushed() -> Result<()> {
    // Arrange: Ops is managed by `engineering` and `sre`; Alex is in Ops through the token's `sre`.
    let h = harness_with(&[("ops", &["engineering", "sre"])]).await?;
    let alex_claims = || claims_in("subject-alex", "alex@example.test", json!(["sre"]));
    let alex = first_sign_in_as(&h, alex_claims(), "alex").await?;
    push_user(&h, "alex@example.test", Some("subject-alex"), true).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;

    // Act: `engineering` is pushed first, with Sam; Alex signs in again; then `sre` is pushed without Alex.
    push_group(&h, "engineering", &[&scim_sam]).await?;
    let after_first = in_team(&me(&h.app, &alex).await?, "ops");
    let (again, _) = sign_in(&h, alex_claims()).await?;
    let again = again.session_cookie.context("no session")?;
    let after_sign_in = in_team(&me(&h.app, &again).await?, "ops");
    push_group(&h, "sre", &[&scim_sam]).await?;
    let after_both = in_team(&me(&h.app, &again).await?, "ops");

    // Assert
    expect_that!(after_first, eq(true));
    expect_that!(after_sign_in, eq(true));
    expect_that!(after_both, eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn renaming_a_group_from_one_teams_name_to_anothers_moves_its_members() -> Result<()> {
    // Arrange: Sam is in Eng through the pushed group `engineering`.
    let h = two_teams().await?;
    let session = first_sign_in_as(&h, claims_in("subject-sam", "sam@example.test", json!([])), "sam").await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    let group = push_group(&h, "engineering", &[&scim_sam]).await?;
    expect_that!(in_team(&me(&h.app, &session).await?, "eng"), eq(true));

    // Act: Okta's rename, a replace with no path.
    let body = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
        "Operations": [{ "op": "replace", "value": { "displayName": "ops" } }],
    });
    let renamed = scim(&h, Method::PATCH, &format!("/scim/v2/Groups/{group}"), Some(body)).await?;
    let after = me(&h.app, &session).await?;

    // Assert
    expect_that!(renamed.status, eq(StatusCode::OK));
    expect_that!(in_team(&after, "eng"), eq(false));
    expect_that!(in_team(&after, "ops"), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deactivating_a_linked_person_takes_back_their_turns_and_empties_their_agent_heaps() -> Result<()> {
    // Arrange: Sam is in Ops through a pushed group, and their agent holds an item in a heap of Ops.
    let h = harness().await?;
    let session = first_sign_in(&h, sam()).await?;
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;
    push_group(&h, "engineering", &[&scim_sam]).await?;
    let user_id = user_id_of(&me(&h.app, &session).await?)?;
    let made = h
        .app
        .send(
            Method::POST,
            "/api/v1/teams/ops/heaps",
            Some(&h.ana),
            Some(json!({ "name": "Work" })),
        )
        .await?;
    let heap = made.body["id"].as_str().context("no heap id")?.to_owned();
    let accepted = h.app.accept_heap(&session, &heap).await?;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    let item = h
        .app
        .create_item(
            &session,
            &heap,
            json!({ "title": "Rotate the certs", "send": { "reach": "one" } }),
        )
        .await?;
    assert_eq!(item.status, StatusCode::CREATED, "{}", item.body);
    let item_url = h.app.item_url(item.body["id"].as_str().context("no item id")?).await?;

    // Act
    let deactivated = patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;
    let read = h.app.send(Method::GET, &item_url, Some(&h.ana), None).await?;
    let entries = h.app.audit_entries(&user_id).await?;

    // Assert
    expect_that!(deactivated.status, eq(StatusCode::OK));
    expect_that!(read.body["turn"], eq(&Value::Null));
    expect_that!(
        entries
            .iter()
            .filter(|(action, _)| action == "agent_heap_removed")
            .count(),
        eq(1)
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn deactivating_a_linked_person_cancels_their_working_email_change_link() -> Result<()> {
    // Arrange: Sam has a password, set while the server had no provider, and asked, on a server with mail, to change the address.
    let h = harness().await?;
    first_sign_in(&h, sam()).await?;
    let without_provider = h.app.with_registration_closed();
    let link = without_provider.make_reset_link("sam").await?;
    let password = "sam has a long password";
    let set_password = without_provider
        .send(
            Method::POST,
            &format!("/api/v1/password-resets/{link}"),
            None,
            Some(json!({ "password": password })),
        )
        .await?;
    let session = set_password.session_cookie.context("no session")?;
    let dir = tempfile::tempdir()?;
    let with_mail = h.app.with_mail(dir.path())?;
    let asked = with_mail
        .send(
            Method::POST,
            "/api/v1/me/email-changes",
            Some(&session),
            Some(json!({ "email": "taker@example.test", "current_password": password })),
        )
        .await?;
    assert_eq!(asked.status, StatusCode::ACCEPTED, "{}", asked.body);
    let mail = &common::wait_for_mails(dir.path(), 1).await?[0];
    let (_, after) = mail.split_once("/change-email/").context("no link in the mail")?;
    let token: String = after
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let scim_sam = push_user(&h, "sam@example.test", Some("subject-sam"), true).await?;

    // Act
    patch(
        &h,
        &format!("/scim/v2/Users/{scim_sam}"),
        json!([{ "op": "replace", "value": { "active": false } }]),
    )
    .await?;
    let applied = with_mail
        .send(Method::POST, &format!("/api/v1/email-changes/{token}"), None, None)
        .await?;

    // Assert
    expect_that!(applied.status, eq(StatusCode::CONFLICT));
    expect_that!(applied.body["code"], eq(&json!("email_change_cancelled")));
    Ok(())
}
