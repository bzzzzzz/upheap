//! `upheap notification list | seen` and the count line of `question list`: what they print and what they change.

mod common;

use anyhow::Result;
use common::{TestCli, TestServer};
use googletest::prelude::*;
use serde_json::{Value, json};

#[gtest]
#[tokio::test]
async fn adding_someone_to_a_team_shows_until_seen() -> Result<()> {
    // Arrange: Ada adds Bob to her team.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let bob = server.register("bob", "Bob").await?;
    server
        .send(
            &ada,
            "POST",
            "/teams",
            Some(json!({ "name": "Infrastructure", "slug": "infra" })),
        )
        .await?;
    let me = server.send(&bob, "GET", "/me", None).await?;
    let join = json!({ "user_id": me["user"]["id"] });
    server.send(&ada, "POST", "/teams/infra/members", Some(join)).await?;
    let cli = TestCli::signed_in(&server, &bob).await?;

    // Act
    let listed = cli.run(&["notification", "list"]).await;
    let json = cli.run(&["notification", "list", "--json"]).await;
    let quiet = cli.run(&["notification", "list", "-q"]).await;
    let waiting = cli.run(&["question", "list"]).await;
    let body: Value = serde_json::from_str(&json.stdout)?;
    let id = body["rows"][0]["id"].as_str().unwrap_or_default().to_owned();
    let seen = cli.run(&["notification", "seen", &id]).await;
    let listed_after = cli.run(&["notification", "list"]).await;
    let quiet_after = cli.run(&["notification", "list", "-q"]).await;
    let waiting_after = cli.run(&["question", "list"]).await;

    // Assert
    expect_that!(listed.exited(0), eq(true));
    expect_that!(listed.stdout.lines().count(), eq(1));
    expect_that!(listed.stdout, contains_substring("new"));
    expect_that!(
        listed.stdout,
        contains_substring("Ada added you to Infrastructure (infra)")
    );
    expect_that!(quiet.stdout, eq(&format!("{id}\n")));
    expect_that!(
        waiting.stdout,
        ends_with("1 new notification: upheap notification list\n")
    );
    expect_that!(seen.exited(0), eq(true));
    expect_that!(seen.stdout, eq("Marked it seen.\n"));
    expect_that!(listed_after.stdout, contains_substring("seen"));
    expect_that!(
        listed_after.stdout,
        contains_substring("Ada added you to Infrastructure (infra)")
    );
    expect_that!(quiet_after.stdout, eq(""));
    expect_that!(waiting_after.stdout, not(contains_substring("new notification")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn seen_all_marks_every_one_and_an_unknown_id_fails() -> Result<()> {
    // Arrange: Ada adds Bob to two teams.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let bob = server.register("bob", "Bob").await?;
    let me = server.send(&bob, "GET", "/me", None).await?;
    for (name, slug) in [("Infrastructure", "infra"), ("Design", "design")] {
        server
            .send(&ada, "POST", "/teams", Some(json!({ "name": name, "slug": slug })))
            .await?;
        let join = json!({ "user_id": me["user"]["id"] });
        server
            .send(&ada, "POST", &format!("/teams/{slug}/members"), Some(join))
            .await?;
    }
    let cli = TestCli::signed_in(&server, &bob).await?;

    // Act
    let all = cli.run(&["notification", "seen", "--all"]).await;
    let quiet = cli.run(&["notification", "list", "-q"]).await;
    let unknown = cli
        .run(&["notification", "seen", "6f0c1c52-2b43-4b0e-9a57-0d6f3c1f4e11"])
        .await;

    // Assert
    expect_that!(all.exited(0), eq(true));
    expect_that!(all.stdout, eq("Marked all your notifications seen.\n"));
    expect_that!(quiet.stdout, eq(""));
    expect_that!(unknown.exited(4), eq(true));
    expect_that!(unknown.stderr, contains_substring("no notification"));
    expect_that!(
        unknown.stderr,
        contains_substring("`upheap notification list` lists your notifications")
    );
    Ok(())
}
