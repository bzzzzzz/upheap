//! `upheap item move`: an item goes to another heap, of its team or another, and the command says what it left behind.

mod common;

use std::sync::Arc;

use anyhow::Result;
use common::{HEAP, TestServer, TestUser, ada_with_items, cli_in_heap, key};
use googletest::prelude::*;
use serde_json::{Value, json};
use service::ScriptedRandom;

/// The random bytes that spell `key`, one per character of Crockford's base32.
fn bytes_of(key: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"0123456789abcdefghjkmnpqrstvwxyz";
    key.bytes()
        .filter_map(|c| ALPHABET.iter().position(|a| *a == c))
        .filter_map(|i| u8::try_from(i).ok())
        .collect()
}

/// Makes the heap `slug` in Ada's personal team.
async fn add_heap(server: &TestServer, ada: &TestUser, name: &str) -> Result<()> {
    server
        .send(ada, "POST", "/teams/ada/heaps", Some(json!({ "name": name })))
        .await?;
    Ok(())
}

#[gtest]
#[tokio::test]
async fn the_item_moves_and_the_command_says_so() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[2])?;

    // Act
    let moved = cli.run(&["item", "move", key, "ada/other"]).await;
    let there = server.read_item(&ada, "ada/other", key).await?;
    let old = cli.run(&["item", "show", key, "--json"]).await;

    // Assert
    expect_that!(moved.stdout, eq(&format!("Moved {key}: Tidy the wiki to ada/other.\n")));
    expect_that!(moved.stderr, eq(""));
    expect_that!(moved.exited(0), eq(true));
    expect_that!(there["id"], eq(&items[2]["id"]));
    expect_that!(there["version"], eq(&json!(2)));
    // The old handle in the default heap still names the item, now in ada/other.
    expect_that!(old.exited(0), eq(true));
    let shown: Value = serde_json::from_str(&old.stdout)?;
    expect_that!(shown["id"], eq(&items[2]["id"]));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_already_in_the_heap_is_left_alone() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[0])?;

    // Act
    let again = cli.run(&["item", "move", key, "ada/personal"]).await;
    let by_slug = cli.run(&["item", "move", key, "personal"]).await;

    // Assert
    expect_that!(again.stdout, eq(&format!("{key} is already in ada/personal.\n")));
    expect_that!(again.exited(0), eq(true));
    expect_that!(by_slug.stdout, eq(&format!("{key} is already in ada/personal.\n")));
    expect_that!(server.read_item(&ada, HEAP, key).await?["version"], eq(&json!(1)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_key_the_heap_already_has_is_replaced_and_quiet_prints_the_key_it_has_now() -> Result<()> {
    // Arrange: both heaps have an item keyed k3x9a and one keyed m4n5p, and the items that move then draw q7r8s and
    // t2v3w.
    let random = Arc::new(ScriptedRandom::default());
    let server = TestServer::start_with_random(random.clone()).await?;
    let ada = server.register("ada", "Ada").await?;
    add_heap(&server, &ada, "Other").await?;
    for key in ["k3x9a", "m4n5p", "k3x9a", "m4n5p", "q7r8s", "t2v3w"] {
        random.push(bytes_of(key));
    }
    let first = server.add_item(&ada, HEAP, json!({ "title": "Mine" })).await?;
    let second = server.add_item(&ada, HEAP, json!({ "title": "Also mine" })).await?;
    server.add_item(&ada, "ada/other", json!({ "title": "Theirs" })).await?;
    server
        .add_item(&ada, "ada/other", json!({ "title": "Theirs too" }))
        .await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let moved = cli.run(&["item", "move", key(&first)?, "ada/other"]).await;
    let quiet = cli.run(&["item", "move", key(&second)?, "ada/other", "-q"]).await;

    // Assert
    expect_that!(key(&first)?, eq("k3x9a"));
    expect_that!(key(&second)?, eq("m4n5p"));
    expect_that!(
        moved.stdout,
        eq("Moved k3x9a: Mine to ada/other.\nIts key is now q7r8s: the heap already had k3x9a.\n")
    );
    expect_that!(quiet.stdout, eq("t2v3w\n"));
    expect_that!(quiet.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn tags_and_values_the_heap_has_no_match_for_are_named() -> Result<()> {
    // Arrange: the first item has the tag Infra, and Area: Backend.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let area = server
        .send(
            &ada,
            "POST",
            "/teams/ada/heaps/personal/parameters",
            Some(json!({ "name": "Area", "options": ["Backend", "Web"] })),
        )
        .await?;
    let item = server
        .edit_item(
            &ada,
            HEAP,
            key(&items[0])?,
            json!({ "parameter_values": { area["id"].as_str().unwrap_or_default(): area["options"][0]["id"] } }),
        )
        .await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let moved = cli.run(&["item", "move", key(&item)?, "ada/other"]).await;

    // Assert
    expect_that!(
        moved.stdout,
        eq(&format!(
            "Moved {}: Rotate the staging certs to ada/other.\n\
             Dropped tags the heap doesn't have: Infra.\n\
             Dropped values the heap has no match for: Area: Backend.\n",
            key(&item)?
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_moves_to_a_heap_of_another_team() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let team = server
        .send(&ada, "POST", "/teams", Some(json!({ "name": "Shared" })))
        .await?;
    let slug = team["slug"].as_str().unwrap_or_default().to_owned();
    server
        .send(
            &ada,
            "POST",
            &format!("/teams/{slug}/heaps"),
            Some(json!({ "name": "Work" })),
        )
        .await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[0])?;

    // Act
    let moved = cli.run(&["item", "move", key, &format!("{slug}/work")]).await;

    // Assert
    expect_that!(moved.stderr, eq(""));
    expect_that!(
        moved.stdout,
        starts_with(format!("Moved {key}: Rotate the staging certs to {slug}/work.\n"))
    );
    expect_that!(moved.exited(0), eq(true));
    expect_that!(
        server.read_item(&ada, &format!("{slug}/work"), key).await?["id"],
        eq(&items[0]["id"])
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_bare_slug_is_looked_for_in_the_items_team_first() -> Result<()> {
    // Arrange: another team has a heap with the same slug as one in Ada's team.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Backlog").await?;
    let team = server
        .send(&ada, "POST", "/teams", Some(json!({ "name": "Shared" })))
        .await?;
    let slug = team["slug"].as_str().unwrap_or_default().to_owned();
    server
        .send(
            &ada,
            "POST",
            &format!("/teams/{slug}/heaps"),
            Some(json!({ "name": "Backlog" })),
        )
        .await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[0])?;

    // Act
    let moved = cli.run(&["item", "move", key, "backlog"]).await;

    // Assert
    expect_that!(moved.stderr, eq(""));
    expect_that!(
        moved.stdout,
        starts_with(format!("Moved {key}: Rotate the staging certs to ada/backlog.\n"))
    );
    expect_that!(moved.exited(0), eq(true));
    expect_that!(
        server.read_item(&ada, "ada/backlog", key).await?["version"],
        eq(&json!(2))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn json_prints_the_item_as_the_server_sent_it() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let key = key(&items[1])?;

    // Act
    let moved = cli.run(&["item", "move", key, "ada/other", "--json"]).await;

    // Assert
    let read: Value = serde_json::from_str(&moved.stdout)?;
    expect_that!(read["key"], eq(key));
    expect_that!(read, eq(&server.read_item(&ada, "ada/other", key).await?));
    expect_that!(moved.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn several_items_move_with_one_command() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (first, second) = (key(&items[1])?, key(&items[2])?);

    // Act
    let moved = cli.run(&["item", "move", first, second, "ada/other"]).await;

    // Assert
    expect_that!(
        moved.stdout,
        eq(&format!(
            "Moved {first}: Write the migration guide to ada/other.\nMoved {second}: Tidy the wiki to ada/other.\nMoved 2 of 2 items.\n"
        ))
    );
    expect_that!(moved.stderr, eq(""));
    expect_that!(moved.exited(0), eq(true));
    expect_that!(
        server.read_item(&ada, "ada/other", first).await?["id"],
        eq(&items[1]["id"])
    );
    expect_that!(
        server.read_item(&ada, "ada/other", second).await?["id"],
        eq(&items[2]["id"])
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_refused_item_is_told_and_the_rest_move() -> Result<()> {
    // Arrange: the first item is done.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    server.set_state(&ada, HEAP, &items[0], "done").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (closed, open) = (key(&items[0])?, key(&items[1])?);

    // Act
    let moved = cli.run(&["item", "move", closed, open, "ada/other"]).await;

    // Assert
    expect_that!(
        moved.stdout,
        eq(&format!(
            "Moved {open}: Write the migration guide to ada/other.\nMoved 1 of 2 items.\n"
        ))
    );
    expect_that!(moved.stderr, starts_with(format!("Not moved {closed}: ")));
    expect_that!(moved.stderr, contains_substring("(item_closed)"));
    expect_that!(
        moved.stderr,
        contains_substring(format!(
            "  hint: reopen it first with `upheap item reopen ada/personal/{closed}`"
        ))
    );
    expect_that!(moved.exited(3), eq(true));
    expect_that!(
        server.read_item(&ada, "ada/other", open).await?["id"],
        eq(&items[1]["id"])
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn quiet_prints_the_keys_of_the_items_that_moved() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (first, second) = (key(&items[0])?, key(&items[1])?);

    // Act
    let moved = cli.run(&["item", "move", first, second, "ada/other", "-q"]).await;

    // Assert
    expect_that!(moved.stdout, eq(&format!("{first}\n{second}\n")));
    expect_that!(moved.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn quiet_still_tells_a_refusal_on_stderr() -> Result<()> {
    // Arrange: the first item is done.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    server.set_state(&ada, HEAP, &items[0], "done").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (closed, open) = (key(&items[0])?, key(&items[1])?);

    // Act
    let moved = cli.run(&["item", "move", closed, open, "ada/other", "-q"]).await;

    // Assert
    expect_that!(moved.stdout, eq(&format!("{open}\n")));
    expect_that!(moved.stderr, starts_with(format!("Not moved {closed}: ")));
    expect_that!(moved.exited(3), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_named_twice_moves_once_and_is_refused_once() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let first = key(&items[0])?;

    // Act
    let moved = cli.run(&["item", "move", first, first, "ada/other"]).await;

    // Assert
    expect_that!(moved.stdout, starts_with(format!("Moved {first}: ")));
    expect_that!(moved.stdout, ends_with("Moved 1 of 2 items.\n"));
    expect_that!(moved.stderr, starts_with(format!("Not moved {first}: ")));
    expect_that!(moved.exited(0), eq(false));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_item_already_in_the_heap_is_sent_and_said_to_be_there() -> Result<()> {
    // Arrange: the second item is in ada/other already.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (first, second) = (key(&items[0])?, key(&items[1])?);
    cli.run(&["item", "move", second, "ada/other"]).await;

    // Act
    let moved = cli
        .run(&[
            "item",
            "move",
            first,
            &format!("ada/other/{second}"),
            "ada/other",
            "--json",
        ])
        .await;
    let human = cli
        .run(&["item", "move", &format!("ada/other/{second}"), first, "ada/other"])
        .await;

    // Assert
    let body: Value = serde_json::from_str(&moved.stdout)?;
    expect_that!(body["moved"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(body["moved"][0]["key"], eq(first));
    expect_that!(body["unchanged"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(body["unchanged"][0]["key"], eq(second));
    expect_that!(moved.exited(0), eq(true));
    // Both are in ada/other by now, so neither counts as moved.
    expect_that!(
        human.stdout,
        eq(&format!(
            "{second} is already in ada/other.\n{first} is already in ada/other.\nMoved 0 of 2 items.\n"
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn json_with_several_items_prints_the_servers_answer() -> Result<()> {
    // Arrange: the first item is done.
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    server.set_state(&ada, HEAP, &items[0], "done").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let (closed, open) = (key(&items[0])?, key(&items[1])?);

    // Act
    let moved = cli.run(&["item", "move", closed, open, "ada/other", "--json"]).await;

    // Assert
    let body: Value = serde_json::from_str(&moved.stdout)?;
    expect_that!(body["moved"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(body["moved"][0], eq(&server.read_item(&ada, "ada/other", open).await?));
    expect_that!(body["not_moved"][0]["id"], eq(&items[0]["id"]));
    expect_that!(body["not_moved"][0]["problem"]["code"], eq("item_closed"));
    expect_that!(moved.stderr, eq(""));
    expect_that!(moved.exited(3), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn an_unreadable_item_fails_the_command_before_anything_moves() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    add_heap(&server, &ada, "Other").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let first = key(&items[0])?;

    // Act
    let moved = cli.run(&["item", "move", first, "zzzzz", "ada/other"]).await;

    // Assert
    expect_that!(moved.stdout, eq(""));
    expect_that!(moved.stderr, contains_substring("no item `zzzzz`"));
    expect_that!(moved.exited(4), eq(true));
    expect_that!(server.read_item(&ada, HEAP, first).await?["version"], eq(&json!(1)));
    Ok(())
}
