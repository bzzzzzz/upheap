//! `upheap work heaps`, `work accept` and `work leave`: the heaps your agent takes work from.

mod common;

use anyhow::Result;
use common::{TestServer, cli_in_heap};
use googletest::prelude::*;
use serde_json::{Value, json};

#[gtest]
#[tokio::test]
async fn a_new_persons_set_is_empty_and_says_how_to_add() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let heaps = cli.run(&["work", "heaps"]).await;
    let quiet = cli.run(&["work", "heaps", "--quiet"]).await;
    let json = cli.run(&["work", "heaps", "--json"]).await;

    // Assert
    expect_that!(heaps.exited(0), eq(true));
    expect_that!(
        heaps.stdout,
        eq("Your agent takes work from no heaps yet. Add one with: upheap work accept <heap>\n")
    );
    expect_that!(quiet.stdout, eq(""));
    expect_that!(
        serde_json::from_str::<Value>(&json.stdout)?,
        eq(&json!({ "heaps": [] }))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn accepting_says_now_then_already_and_the_heap_is_listed() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let first = cli.run(&["work", "accept", "ada/personal"]).await;
    let again = cli.run(&["work", "accept", "personal"]).await;
    let quiet_accept = cli.run(&["work", "accept", "personal", "--quiet"]).await;
    let heaps = cli.run(&["work", "heaps"]).await;
    let quiet = cli.run(&["work", "heaps", "--quiet"]).await;
    let json = cli.run(&["work", "heaps", "--json"]).await;

    // Assert
    expect_that!(first.exited(0), eq(true));
    expect_that!(
        first.stdout,
        eq("Your agent now takes work from Personal (ada/personal).\n")
    );
    expect_that!(
        again.stdout,
        eq("Your agent already takes work from Personal (ada/personal).\n")
    );
    expect_that!(quiet_accept.stdout, eq("ada/personal\n"));
    expect_that!(heaps.stdout, contains_regex(r"(?m)^HEAP\s+NAME$"));
    expect_that!(heaps.stdout, contains_regex(r"(?m)^ada/personal\s+Personal$"));
    expect_that!(quiet.stdout, eq("ada/personal\n"));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["heaps"][0]["slug"], eq(&json!("personal")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_says_no_longer_then_didnt() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    cli.run(&["work", "accept", "personal"]).await;

    // Act
    let first = cli.run(&["work", "leave", "personal"]).await;
    let again = cli.run(&["work", "leave", "ada/personal"]).await;
    let heaps = cli.run(&["work", "heaps", "--quiet"]).await;

    // Assert
    expect_that!(first.exited(0), eq(true));
    expect_that!(
        first.stdout,
        eq("Your agent no longer takes work from Personal (ada/personal).\n")
    );
    expect_that!(
        again.stdout,
        eq("Your agent didn't take work from Personal (ada/personal).\n")
    );
    expect_that!(heaps.stdout, eq(""));
    Ok(())
}
