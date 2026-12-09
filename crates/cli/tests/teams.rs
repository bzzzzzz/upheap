//! `upheap team leave | blocks | unblock`: what they print and what they change.

mod common;

use anyhow::Result;
use common::{TestCli, TestServer};
use googletest::prelude::*;
use serde_json::{Value, json};

#[gtest]
#[tokio::test]
async fn leaving_with_a_block_lists_the_block_and_unblock_lifts_it() -> Result<()> {
    // Arrange: Bob is a member of Ada's team.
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
    let left = cli.run(&["team", "leave", "infra", "--block"]).await;
    let listed = cli.run(&["team", "blocks"]).await;
    let quiet = cli.run(&["team", "blocks", "-q"]).await;
    let json = cli.run(&["team", "blocks", "--json"]).await;
    let unblocked = cli.run(&["team", "unblock", "infra"]).await;
    let empty = cli.run(&["team", "blocks"]).await;

    // Assert
    expect_that!(left.exited(0), eq(true));
    expect_that!(
        left.stdout,
        eq(
            "Left infra. Its admins can't add you again until you run `upheap team unblock infra` or join through one of its invite links.\n"
        )
    );
    expect_that!(listed.exited(0), eq(true));
    expect_that!(listed.stdout, starts_with("infra  Infrastructure  blocked "));
    expect_that!(quiet.stdout, eq("infra\n"));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["blocks"][0]["team"]["slug"], eq("infra"));
    expect_that!(unblocked.exited(0), eq(true));
    expect_that!(unblocked.stdout, eq("Unblocked infra. Its admins can add you again.\n"));
    expect_that!(
        empty.stdout,
        eq("You haven't blocked any team. `upheap team leave <team> --block` makes one.\n")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn unblocking_a_team_that_isnt_blocked_says_so_and_succeeds() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act
    let unblocked = cli.run(&["team", "unblock", "nope"]).await;

    // Assert
    expect_that!(unblocked.exited(0), eq(true));
    expect_that!(
        unblocked.stdout,
        eq("You haven't blocked nope; `upheap team blocks` lists the teams you blocked.\n")
    );
    Ok(())
}
