//! `upheap item send | take-back`: sending an item to an agent, and taking it back, twice too.

mod common;

use anyhow::Result;
use common::{HEAP, TestCli, TestServer, ada_with_items, cli_in_heap, key};
use googletest::prelude::*;
use serde_json::{Value, json};

#[gtest]
#[tokio::test]
async fn send_opens_a_turn_to_the_next_stable_state_and_says_where_it_goes() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (first, second) = (key(&items[0])?, key(&items[1])?);

    // Act
    let sent = cli.run(&["item", "send", first]).await;
    let as_json = cli.run(&["item", "send", second, "--json"]).await;

    // Assert
    expect_that!(
        sent.stdout,
        eq(&format!(
            "Sent {first}: Rotate the staging certs. Turn: to with context.\n"
        ))
    );
    expect_that!(sent.exited(0), eq(true));
    let turn = server.read_item(&ada, HEAP, first).await?["turn"].clone();
    expect_that!(turn["reach"], eq("one"));
    expect_that!(turn["goal"], eq("with_context"));
    let printed: Value = serde_json::from_str(&as_json.stdout)?;
    expect_that!(printed["key"], eq(second));
    expect_that!(printed["turn"]["goal"], eq("with_context"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn send_all_the_way_with_a_line_from_stdin_tells_the_agent() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[0])?;
    cli.stdin = b"Use the new CA.\n".to_vec();

    // Act
    let sent = cli.run(&["item", "send", key, "--all-the-way", "--line", "-"]).await;

    // Assert
    expect_that!(
        sent.stdout,
        eq(&format!(
            "Sent {key}: Rotate the staging certs. Turn: to defined, all the way. \"Use the new CA.\".\n"
        ))
    );
    let turn = server.read_item(&ada, HEAP, key).await?["turn"].clone();
    expect_that!(turn["reach"], eq("all_the_way"));
    expect_that!(turn["line"], eq("Use the new CA."));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn take_back_ends_the_turn_and_repeating_it_is_no_error() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[0])?;
    cli.run(&["item", "send", key, "-q"]).await;

    // Act
    let taken = cli.run(&["item", "take-back", key]).await;
    let again = cli.run(&["item", "take-back", key]).await;

    // Assert
    let line = format!("No agent has {key}: Rotate the staging certs.\n");
    expect_that!(taken.stdout, eq(&line));
    expect_that!(taken.exited(0), eq(true));
    expect_that!(again.stdout, eq(&line));
    expect_that!(again.exited(0), eq(true));
    expect_that!(server.read_item(&ada, HEAP, key).await?["turn"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unknown_item_is_not_found() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let sent = cli.run(&["item", "send", "zzzzz"]).await;

    // Assert
    expect_that!(sent.exited(4), eq(true));
    expect_that!(
        sent.stderr,
        contains_substring("`upheap item list` lists the heap's items")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn send_in_a_heap_your_agent_doesnt_take_work_from_is_refused_until_accept_heap() -> Result<()> {
    // Arrange: Ada's agent takes work from no heap.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let item = server
        .add_item(&ada, HEAP, serde_json::json!({ "title": "Rotate the certs" }))
        .await?;
    let key = key(&item)?;

    // Act
    let refused = cli.run(&["item", "send", key]).await;
    let sent = cli.run(&["item", "send", key, "--accept-heap"]).await;
    let heaps = cli.run(&["work", "heaps", "--quiet"]).await;

    // Assert
    expect_that!(refused.exited(3), eq(true));
    expect_that!(
        refused.stderr,
        contains_substring(format!(
            "error: your agent doesn't take work from {HEAP} (heap_not_agents)\nhint: run the same command again with --accept-heap to add {HEAP} to your default heaps and send"
        ))
    );
    expect_that!(sent.exited(0), eq(true));
    expect_that!(sent.stdout, contains_substring(format!("Sent {key}:")));
    expect_that!(heaps.stdout, eq(&format!("{HEAP}\n")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_teammates_edit_of_an_item_another_person_sent_is_refused_with_the_take_back_hint() -> Result<()> {
    // Arrange: Ada sent an item of a shared heap, and Ben is a member of its team.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let ben = server.register("ben", "Ben").await?;
    server
        .send(&ada, "POST", "/teams", Some(json!({ "name": "Crew", "slug": "crew" })))
        .await?;
    server
        .send(&ada, "POST", "/teams/crew/heaps", Some(json!({ "name": "Work" })))
        .await?;
    let ben_id = server.send(&ben, "GET", "/me", None).await?["user"]["id"].clone();
    server
        .send(&ada, "POST", "/teams/crew/members", Some(json!({ "user_id": ben_id })))
        .await?;
    server.send(&ada, "PUT", "/teams/crew/heaps/work/agent", None).await?;
    let item = server
        .add_item(&ada, "crew/work", json!({ "title": "Rotate the certs" }))
        .await?;
    let key = key(&item)?;
    server
        .send(
            &ada,
            "POST",
            &format!("/teams/crew/heaps/work/items/{key}/turn"),
            Some(json!({ "reach": "one" })),
        )
        .await?;
    let mut cli = TestCli::signed_in(&server, &ben).await?;
    cli.env.heap = Some("crew/work".to_owned());

    // Act
    let refused = cli.run(&["item", "edit", key, "--need", "critical"]).await;

    // Assert
    expect_that!(refused.exited(3), eq(true));
    expect_that!(
        refused.stderr,
        eq(&format!(
            "error: Ada's agent has this item (item_held)\nhint: upheap item take-back {key}\n"
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_send_with_an_old_changed_at_is_refused_with_the_new_one_in_the_hint() -> Result<()> {
    // Arrange: Ada and Ben share a heap; Ben reads an item, then Ada comments on it.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let ben = server.register("ben", "Ben").await?;
    server
        .send(&ada, "POST", "/teams", Some(json!({ "name": "Crew", "slug": "crew" })))
        .await?;
    server
        .send(&ada, "POST", "/teams/crew/heaps", Some(json!({ "name": "Work" })))
        .await?;
    let ben_id = server.send(&ben, "GET", "/me", None).await?["user"]["id"].clone();
    server
        .send(&ada, "POST", "/teams/crew/members", Some(json!({ "user_id": ben_id })))
        .await?;
    server.send(&ben, "PUT", "/teams/crew/heaps/work/agent", None).await?;
    let item = server
        .add_item(&ada, "crew/work", json!({ "title": "Rotate the certs" }))
        .await?;
    let key = key(&item)?;
    let mut cli = TestCli::signed_in(&server, &ben).await?;
    cli.env.heap = Some("crew/work".to_owned());
    server.advance(domain::Duration::from_minutes(1));
    let shown = cli.run(&["item", "show", key]).await;
    let old = server.read_item(&ben, "crew/work", key).await?["changed_at"]
        .as_i64()
        .unwrap_or_default();
    server.advance(domain::Duration::from_minutes(1));
    server
        .send(
            &ada,
            "POST",
            &format!("/teams/crew/heaps/work/items/{key}/comments"),
            Some(json!({ "body": "Check the chain." })),
        )
        .await?;
    let new = server.read_item(&ben, "crew/work", key).await?["changed_at"]
        .as_i64()
        .unwrap_or_default();

    // Act
    let refused = cli.run(&["item", "send", key, "--changed-at", &old.to_string()]).await;
    let sent = cli.run(&["item", "send", key, "--changed-at", &new.to_string()]).await;

    // Assert
    expect_that!(shown.stdout, contains_substring(format!("Changed at    {old}")));
    expect_that!(refused.exited(3), eq(true));
    expect_that!(
        refused.stderr,
        eq(&format!(
            "error: Ada commented on \"Rotate the certs\" since you read it (item_changed)\nhint: read the item with `upheap item show`, then run the same command again with --changed-at {new}\n"
        ))
    );
    expect_that!(sent.exited(0), eq(true));
    Ok(())
}
