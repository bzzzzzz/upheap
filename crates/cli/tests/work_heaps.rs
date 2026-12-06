//! `upheap work heaps`, `work accept` and `work leave`: the heaps this host takes work from.
//! A host with no heaps of its own takes work from the default heaps; the host-specific cases are in `agents_per_host`.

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
        eq(
            "ada-laptop takes work from your default heaps; there are none yet. Add one with: upheap work accept <heap>\n"
        )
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
        eq("Your default heaps now include Personal (ada/personal).\n")
    );
    expect_that!(
        again.stdout,
        eq("Your default heaps already include Personal (ada/personal).\n")
    );
    expect_that!(quiet_accept.stdout, eq("ada/personal\n"));
    expect_that!(
        heaps.stdout,
        starts_with("ada-laptop takes work from your default heaps:\n")
    );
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
        eq("Your default heaps no longer include Personal (ada/personal).\n")
    );
    expect_that!(
        again.stdout,
        eq("Your default heaps didn't include Personal (ada/personal).\n")
    );
    expect_that!(heaps.stdout, eq(""));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn leaving_a_heap_where_the_agent_holds_items_lists_them_and_exits_3_until_take_back() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    cli.run(&["work", "accept", "personal"]).await;
    let first = server
        .add_item(&ada, "ada/personal", json!({ "title": "Rotate the certs" }))
        .await?;
    let second = server
        .add_item(&ada, "ada/personal", json!({ "title": "Update the footer links" }))
        .await?;
    let (first, second) = (
        first["key"].as_str().unwrap_or_default(),
        second["key"].as_str().unwrap_or_default(),
    );
    cli.run(&["item", "send", first, "--quiet"]).await;
    cli.run(&["item", "send", second, "--quiet"]).await;

    // Act
    let preview = cli.run(&["work", "leave", "personal"]).await;
    let quiet = cli.run(&["work", "leave", "personal", "--quiet"]).await;
    let json_preview = cli.run(&["work", "leave", "personal", "--json"]).await;
    let done = cli.run(&["work", "leave", "personal", "--take-back"]).await;

    // Assert
    expect_that!(preview.exited(3), eq(true));
    expect_that!(
        preview.stdout,
        all![
            contains_substring("Your agent holds 2 items in Personal (ada/personal):\n  taken back now:         "),
            contains_substring(format!("{first}  Rotate the certs\n")),
            contains_substring(format!("{second}  Update the footer links\n")),
            ends_with("Nothing changed. Run again with --take-back to go on.\n")
        ]
    );
    expect_that!(quiet.exited(3), eq(true));
    expect_that!(quiet.stdout, eq(""));
    expect_that!(json_preview.exited(3), eq(true));
    expect_that!(
        serde_json::from_str::<Value>(&json_preview.stdout)?["changed"],
        eq(&json!(false))
    );
    expect_that!(done.exited(0), eq(true));
    expect_that!(
        done.stdout,
        eq("Your default heaps no longer include Personal (ada/personal). Took back 2 items; 0 runs finish first.\n")
    );
    Ok(())
}
