//! `upheap doc add | revise | show | list` and the Documents section of `upheap item show`.

mod common;

use anyhow::Result;
use common::{HEAP, TestCli, TestServer, ada_with_items, cli_in_heap, key};
use googletest::prelude::*;
use serde_json::Value;

// The tab checks that `show --quiet` gives the source back byte for byte.
const FIRST: &str = "# Rotate the certs\n\nUse the internal CA.\n\n- one\n- two\n\n```make\nall:\n\tbuild\n```\n";
const SECOND: &str = "# Rotate the certs, again\n\nUse the internal CA.\n\nAnd then check.\n";

/// A server with Ada, her CLI and an item's key.
async fn with_item() -> Result<(TestServer, TestCli, String)> {
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let item = key(&items[0])?.to_owned();
    let cli = cli_in_heap(&server, &ada).await?;
    Ok((server, cli, item))
}

/// Writes `text` to a file in `dir` and returns its path.
fn file(dir: &tempfile::TempDir, name: &str, text: &str) -> Result<String> {
    let path = dir.path().join(name);
    std::fs::write(&path, text)?;
    Ok(path.to_string_lossy().into_owned())
}

#[gtest]
#[tokio::test]
async fn doc_add_publishes_a_file_and_prints_the_name_and_a_link() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let path = file(&dir, "plan.md", FIRST)?;

    // Act
    let human = cli.run(&["doc", "add", &item, "--file", &path]).await;
    let quiet = cli.run(&["doc", "add", &item, "--file", &path, "--quiet"]).await;
    let json = cli.run(&["doc", "add", &item, "--file", &path, "--json"]).await;

    // Assert
    expect_that!(human.exited(0), eq(true));
    expect_that!(human.stdout, starts_with(format!("Published {item}.d1 v1: ")));
    expect_that!(human.stdout, ends_with(format!("/h/ada/personal/{item}/d1\n")));
    expect_that!(quiet.stdout, eq(&format!("{item}.d2\n")));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["document"]["number"], eq(3));
    expect_that!(body["title"], eq("Rotate the certs"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_add_reads_stdin_and_takes_the_title_from_the_flag_when_given() -> Result<()> {
    // Arrange
    let (_server, mut cli, item) = with_item().await?;
    cli.stdin = b"No heading here.\n".to_vec();

    // Act
    let added = cli
        .run(&["doc", "add", &item, "--file", "-", "--title", "Given", "--json"])
        .await;
    let shown = cli.run(&["doc", "show", &format!("{item}.d1"), "--json"]).await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    let body: Value = serde_json::from_str(&shown.stdout)?;
    expect_that!(body["title"], eq("Given"));
    expect_that!(body["source"], eq("No heading here.\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_add_without_a_heading_or_a_title_fails_before_any_request() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let item = key(&items[0])?.to_owned();
    let cli = cli_in_heap(&server, &ada).await?;
    let dir = tempfile::tempdir()?;
    let path = file(&dir, "plan.md", "## Not a title\n\ntext\n")?;

    // Act
    let outcome = cli.run(&["doc", "add", &item, "--file", &path]).await;

    // Assert
    expect_that!(outcome.exited(2), eq(true));
    expect_that!(outcome.stderr, contains_substring("has no `# ` heading"));
    let read = server.read_item(&ada, HEAP, &item).await?;
    expect_that!(read["documents"].as_array().map(Vec::len), some(eq(0)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_revise_publishes_the_next_version() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", FIRST)?])
        .await;
    let name = format!("{item}.d1");

    // Act
    let revised = cli
        .run(&["doc", "revise", &name, "--file", &file(&dir, "two.md", SECOND)?])
        .await;
    let missing = cli
        .run(&[
            "doc",
            "revise",
            &format!("{item}.d9"),
            "--file",
            &file(&dir, "two.md", SECOND)?,
        ])
        .await;

    // Assert
    expect_that!(revised.exited(0), eq(true));
    expect_that!(revised.stdout, starts_with(format!("Published {name} v2: ")));
    expect_that!(revised.stdout, ends_with(format!("/{item}/d1\n")));
    expect_that!(missing.exited(4), eq(true));
    expect_that!(missing.stderr, contains_substring(format!("no document `{item}.d9`")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_show_prints_a_version_its_source_or_its_blocks() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", FIRST)?])
        .await;
    let name = format!("{item}.d1");
    cli.run(&["doc", "revise", &name, "--file", &file(&dir, "two.md", SECOND)?])
        .await;

    // Act
    let latest = cli.run(&["doc", "show", &name]).await;
    let first = cli.run(&["doc", "show", &name, "--version", "1", "--quiet"]).await;
    let blocks = cli.run(&["doc", "show", &name, "--blocks"]).await;
    let unknown_version = cli.run(&["doc", "show", &name, "--version", "7"]).await;

    // Assert
    expect_that!(latest.exited(0), eq(true));
    let lines: Vec<&str> = latest.stdout.lines().collect();
    expect_that!(lines[0], eq(&format!("{name}  Rotate the certs, again")));
    expect_that!(lines[1], starts_with("v2 of 2 · "));
    expect_that!(lines[2], ends_with(format!("/h/ada/personal/{item}/d1")));
    expect_that!(lines[3], eq(""));
    expect_that!(lines[4..].join("\n") + "\n", eq(SECOND));
    expect_that!(first.stdout, eq(FIRST));
    expect_that!(
        blocks.stdout,
        contains_substring("] heading\n    # Rotate the certs, again\n\n[")
    );
    expect_that!(blocks.stdout, contains_substring("] paragraph\n    And then check."));
    expect_that!(unknown_version.exited(4), eq(true));
    expect_that!(unknown_version.stderr, contains_substring(format!("{name} v7")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_list_and_item_show_list_the_documents_with_their_latest_title() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let before = cli.run(&["doc", "list", &item]).await;
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", FIRST)?])
        .await;
    cli.run(&[
        "doc",
        "revise",
        &format!("{item}.d1"),
        "--file",
        &file(&dir, "two.md", SECOND)?,
    ])
    .await;

    // Act
    let listed = cli.run(&["doc", "list", &item]).await;
    let quiet = cli.run(&["doc", "list", &item, "-q"]).await;
    let shown = cli.run(&["item", "show", &item]).await;
    let unknown = cli.run(&["doc", "list", "nokey"]).await;

    // Assert
    expect_that!(before.stdout, eq(&format!("No documents on {item}.\n")));
    expect_that!(
        listed.stdout,
        starts_with(format!("{item}.d1  Rotate the certs, again  v2  Ada"))
    );
    expect_that!(quiet.stdout, eq(&format!("{item}.d1\n")));
    expect_that!(
        shown.stdout,
        contains_substring(format!("\nDocuments\n  {item}.d1  Rotate the certs, again  v2  Ada"))
    );
    expect_that!(unknown.exited(4), eq(true));
    expect_that!(unknown.stderr, contains_substring("upheap item list"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_source_with_an_image_is_refused_with_the_servers_message() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let path = file(&dir, "image.md", "# Pictures\n\n![a chart](chart.png)\n")?;

    // Act
    let outcome = cli.run(&["doc", "add", &item, "--file", &path]).await;

    // Assert
    expect_that!(outcome.exited(0), eq(false));
    expect_that!(outcome.stderr, contains_substring("images_not_supported"));
    Ok(())
}
