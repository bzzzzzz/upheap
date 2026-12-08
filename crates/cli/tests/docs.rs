//! `upheap doc add | revise | show | list` and the Documents section of `upheap item show`.

mod common;

use anyhow::Result;
use common::{HEAP, TestCli, TestServer, ada_with_items, cli_in_a_run, cli_in_heap, key};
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

const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

fn address_of(bytes: &[u8]) -> String {
    format!(
        "image:{}",
        domain::document_image::ImageAddress::from_bytes(bytes).sha()
    )
}

#[gtest]
#[tokio::test]
async fn doc_add_uploads_the_local_images_and_names_them_by_address() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("mockup.png"), PNG)?;
    let source = "# Mockups\n\nSee ![the mockup](./mockup.png \"t\") and ![again](mockup.png), or ![remote](https://x.test/a.png).\n";
    let path = file(&dir, "plan.md", source)?;
    let address = address_of(PNG);

    // Act
    let added = cli.run(&["doc", "add", &item, "--file", &path]).await;
    let shown = cli.run(&["doc", "show", &format!("{item}.d1"), "--quiet"]).await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    expect_that!(
        shown.stdout,
        eq(&format!(
            "# Mockups\n\nSee ![the mockup]({address} \"t\") and ![again]({address}), or ![remote](https://x.test/a.png).\n"
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_missing_image_file_is_a_usage_error_before_anything_is_published() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let path = file(&dir, "plan.md", "# Plan\n\n![a](./gone.png)\n")?;

    // Act
    let added = cli.run(&["doc", "add", &item, "--file", &path]).await;
    let listed = cli.run(&["doc", "list", &item, "--quiet"]).await;

    // Assert
    expect_that!(added.exited(2), eq(true));
    expect_that!(added.stderr, contains_substring("./gone.png"));
    expect_that!(
        added.stderr,
        contains_substring(dir.path().join("./gone.png").display().to_string())
    );
    expect_that!(listed.stdout, eq(""));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_file_that_is_not_an_image_is_refused_by_the_server_naming_the_path() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("a.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"/>")?;
    let path = file(&dir, "plan.md", "# Plan\n\n![a](a.svg)\n")?;

    // Act
    let added = cli.run(&["doc", "add", &item, "--file", &path]).await;

    // Assert
    expect_that!(added.exited(2), eq(true));
    expect_that!(added.stderr, contains_substring("`a.svg`"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_revise_leaves_image_addresses_alone() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("mockup.png"), PNG)?;
    cli.run(&[
        "doc",
        "add",
        &item,
        "--file",
        &file(&dir, "one.md", "# P\n\n![a](mockup.png)\n")?,
    ])
    .await;
    let name = format!("{item}.d1");
    let shown = cli.run(&["doc", "show", &name, "--quiet"]).await;
    // The directory has no image any more: nothing is read, and nothing is uploaded.
    std::fs::remove_file(dir.path().join("mockup.png"))?;

    // Act
    let revised = cli
        .run(&["doc", "revise", &name, "--file", &file(&dir, "two.md", &shown.stdout)?])
        .await;
    let again = cli.run(&["doc", "show", &name, "--quiet"]).await;

    // Assert
    expect_that!(revised.exited(0), eq(true));
    expect_that!(again.stdout, eq(&shown.stdout));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_add_naming_an_image_address_the_item_lacks_is_refused_with_the_address_and_a_hint() -> Result<()> {
    // Arrange: the address of an image never uploaded to this item.
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let address = address_of(PNG);
    let path = file(&dir, "plan.md", &format!("# Plan\n\n![a]({address})\n"))?;

    // Act
    let added = cli.run(&["doc", "add", &item, "--file", &path]).await;
    let listed = cli.run(&["doc", "list", &item, "--quiet"]).await;

    // Assert
    expect_that!(added.exited(3), eq(true));
    expect_that!(
        added.stderr,
        contains_substring(format!("error: the item has no image {address} (missing_image)"))
    );
    expect_that!(
        added.stderr,
        contains_substring("hint: where the source names the image by its address")
    );
    expect_that!(listed.stdout, eq(""));
    Ok(())
}

const BLOCKS_V1: &str = "# Plan\n\nBlock A.\n\nBlock B.\n";
const BLOCKS_V2: &str = "# Plan\n\nBlock A.\n\nBlock B, edited.\n";

/// The key of the block of version `version` of `doc` whose text starts with `text`, from `doc show --blocks`.
async fn block_key(cli: &TestCli, doc: &str, version: &str, text: &str) -> Result<String> {
    let shown = cli.run(&["doc", "show", doc, "--version", version, "--blocks"]).await;
    let lines: Vec<&str> = shown.stdout.lines().collect();
    let at = lines
        .iter()
        .position(|line| line.trim() == text)
        .ok_or_else(|| anyhow::anyhow!("no block {text:?} in {}", shown.stdout))?;
    let head = lines[..at]
        .iter()
        .rev()
        .find(|line| line.starts_with('['))
        .ok_or_else(|| anyhow::anyhow!("no head line"))?;
    Ok(head[1..head.find(']').unwrap_or(1)].to_owned())
}

#[gtest]
#[tokio::test]
async fn doc_comments_shows_threads_with_the_quote_and_the_replies_indented() -> Result<()> {
    // Arrange
    let (_server, mut cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let doc = format!("{item}.d1");
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", BLOCKS_V1)?])
        .await;
    let key_a = block_key(&cli, &doc, "1", "Block A.").await?;
    let on_block = file(&dir, "a.md", "Is this right?\n\nSecond line.\n")?;
    let on_document = file(&dir, "d.md", "Overall: good.\n")?;
    let reply = file(&dir, "r.md", "Yes.\n")?;

    // Act
    let block = cli
        .run(&["doc", "comment", &doc, "--block", &key_a, "--file", &on_block])
        .await;
    cli.stdin = b"Via stdin.\n".to_vec();
    let whole = cli.run(&["doc", "comment", &doc, "--file", "-", "--quiet"]).await;
    let whole_file = cli
        .run(&["doc", "comment", &doc, "--file", &on_document, "--json"])
        .await;
    let both = cli.run(&["doc", "comment", &doc, "Text", "--file", &on_document]).await;
    let neither = cli.run(&["doc", "comment", &doc]).await;
    let replied = cli.run(&["doc", "reply", &doc, "c1", "--file", &reply]).await;
    let to_reply = cli.run(&["doc", "reply", &doc, "4", "--file", &reply, "-q"]).await;
    let positional = cli.run(&["doc", "comment", &doc, "Said inline.", "--quiet"]).await;
    let shown = cli.run(&["doc", "comments", &doc]).await;
    let quiet = cli.run(&["doc", "comments", &doc, "-q"]).await;

    // Assert
    expect_that!(block.stdout, eq(&format!("Commented on {doc} (c1).\n")));
    expect_that!(whole.stdout, eq("c2\n"));
    expect_that!(positional.stdout, eq("c6\n"));
    expect_that!(both.exited(0), eq(false));
    expect_that!(neither.exited(0), eq(false));
    let body: Value = serde_json::from_str(&whole_file.stdout)?;
    expect_that!(body["comments"].as_array().map(Vec::len), some(eq(3)));
    expect_that!(replied.stdout, eq(&format!("Replied on {doc} (c4, in c1's thread).\n")));
    expect_that!(to_reply.stdout, eq("c5\n"));
    expect_that!(
        shown.stdout,
        starts_with(format!("c1  on [{key_a}] · v1\n    > Block A.\nc1  Ada, "))
    );
    expect_that!(
        shown.stdout,
        contains_substring("\n    Is this right?\n\n    Second line.\n")
    );
    expect_that!(shown.stdout, contains_substring("\n  c4  Ada, "));
    expect_that!(shown.stdout, contains_substring("\n      Yes.\n  c5  Ada, "));
    expect_that!(
        shown.stdout,
        contains_substring("\n\nc2  on the document · v1\nc2  Ada, ")
    );
    expect_that!(quiet.stdout, eq("c1\nc2\nc3\nc6\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_comments_since_a_version_shows_the_threads_with_a_comment_made_since_it_was_published() -> Result<()> {
    // Arrange
    let (server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let doc = format!("{item}.d1");
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", BLOCKS_V1)?])
        .await;
    let text = file(&dir, "c.md", "A comment.\n")?;
    cli.run(&["doc", "comment", &doc, "--file", &text]).await;
    server.advance(domain::Duration::from_millis(1));
    cli.run(&["doc", "revise", &doc, "--file", &file(&dir, "two.md", BLOCKS_V2)?])
        .await;
    server.advance(domain::Duration::from_millis(1));
    cli.run(&["doc", "comment", &doc, "--file", &text, "--version", "2"])
        .await;
    cli.run(&["doc", "comment", &doc, "--file", &text, "--version", "1"])
        .await;
    server.advance(domain::Duration::from_millis(1));
    cli.run(&["doc", "revise", &doc, "--file", &file(&dir, "three.md", BLOCKS_V1)?])
        .await;
    server.advance(domain::Duration::from_millis(1));
    let none = cli.run(&["doc", "comments", &doc, "--since-version", "3"]).await;
    let no_version = cli.run(&["doc", "comments", &doc, "--since-version", "4"]).await;

    // Act
    let since = cli.run(&["doc", "comments", &doc, "--since-version", "2"]).await;
    let quiet = cli.run(&["doc", "comments", &doc, "--since-version", "2", "-q"]).await;
    let unknown_version = cli
        .run(&["doc", "comment", &doc, "--file", &text, "--version", "9"])
        .await;
    let unknown_block = cli
        .run(&["doc", "comment", &doc, "--file", &text, "--block", "nope"])
        .await;

    // Assert
    expect_that!(since.stdout, starts_with("c2  on the document · v2\n"));
    expect_that!(since.stdout, not(contains_substring("c1 ")));
    expect_that!(since.stdout, contains_substring("\n\nc3  on the document · v1\n"));
    expect_that!(quiet.stdout, eq("c2\nc3\n"));
    expect_that!(none.stdout, eq(&format!("No comments on {doc} since v3.\n")));
    expect_that!(no_version.exited(0), eq(false));
    expect_that!(no_version.stderr, contains_substring("v4"));
    expect_that!(unknown_version.stderr, contains_substring("no such version"));
    expect_that!(unknown_block.stderr, contains_substring("no block"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_show_and_doc_list_count_the_comments_and_the_new_ones() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let doc = format!("{item}.d1");
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", BLOCKS_V1)?])
        .await;
    let before = cli.run(&["doc", "list", &item]).await;
    let text = file(&dir, "c.md", "A comment.\n")?;
    cli.run(&["doc", "comment", &doc, "--file", &text]).await;

    // Act
    let one = cli.run(&["doc", "list", &item]).await;
    cli.run(&["doc", "comment", &doc, "--file", &text]).await;
    let shown = cli.run(&["item", "show", &item]).await;

    // Assert
    expect_that!(before.stdout, not(contains_substring("comment")));
    expect_that!(one.stdout.trim_end(), ends_with("1 comment, 1 new"));
    expect_that!(shown.stdout, contains_substring("2 comments, 2 new\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_bad_comment_argument_is_a_usage_error_and_an_unknown_comment_is_not_found() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    let doc = format!("{item}.d1");
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", BLOCKS_V1)?])
        .await;
    let text = file(&dir, "c.md", "A reply.\n")?;

    // Act
    let bad = cli.run(&["doc", "reply", &doc, "three", "--file", &text]).await;
    let missing = cli.run(&["doc", "reply", &doc, "c9", "--file", &text]).await;

    // Assert
    expect_that!(bad.exited(2), eq(true));
    expect_that!(
        bad.stderr,
        contains_substring("not a comment number: three; give c3 or 3")
    );
    expect_that!(missing.exited(4), eq(true));
    expect_that!(missing.stderr, contains_substring(format!("{doc} c9")));
    Ok(())
}

const DIFF_FIRST: &str = "# Rotate the certs\n\nUse the internal CA.\n\nKeep the old key.\n\n- one\n- two\n\nKeep the log.\n\n```mermaid\ngraph TD; A-->B\n```\n";
const DIFF_SECOND: &str = "# Rotate the certs, again\n\nUse the external CA.\n\nKeep the old key.\n\nKeep the log.\n\n```mermaid\ngraph TD; A-->C\n```\n\nAnd then check.\n";

#[gtest]
#[tokio::test]
async fn doc_diff_prints_what_changed_between_two_versions() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", DIFF_FIRST)?])
        .await;
    let name = format!("{item}.d1");
    cli.run(&["doc", "revise", &name, "--file", &file(&dir, "two.md", DIFF_SECOND)?])
        .await;

    // Act
    let human = cli.run(&["doc", "diff", &name]).await;
    let pair = cli.run(&["doc", "diff", &name, "--from", "1", "--to", "2"]).await;
    let json = cli.run(&["doc", "diff", &name, "--json"]).await;
    let quiet = cli.run(&["doc", "diff", &name, "--quiet"]).await;

    // Assert
    expect_that!(human.exited(0), eq(true));
    expect_that!(human.stdout, contains_substring(format!("{name}  v1 → v2: ")));
    expect_that!(
        human.stdout,
        contains_substring("Title: Rotate the certs → Rotate the certs, again\n")
    );
    expect_that!(
        human.stdout,
        contains_substring("~ Use the [-internal-]{+external+} CA.\n")
    );
    expect_that!(human.stdout, contains_substring("\n+ And then check.\n"));
    expect_that!(human.stdout, contains_substring("\n- - one\n- - two\n"));
    expect_that!(human.stdout, contains_substring("\n… 1 unchanged block\n"));
    expect_that!(
        human.stdout,
        contains_substring("- ```mermaid\n- graph TD; A-->B\n- ```\n+ ```mermaid\n+ graph TD; A-->C\n+ ```\n")
    );
    expect_that!(pair.stdout, eq(&human.stdout));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["blocks"].as_array().map(Vec::len), some(gt(0)));
    expect_that!(quiet.exited(0), eq(true));
    expect_that!(quiet.stdout, starts_with("~ "));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn doc_diff_refuses_a_first_version_and_names_a_missing_one() -> Result<()> {
    // Arrange
    let (_server, cli, item) = with_item().await?;
    let dir = tempfile::tempdir()?;
    cli.run(&["doc", "add", &item, "--file", &file(&dir, "one.md", DIFF_FIRST)?])
        .await;
    let name = format!("{item}.d1");

    // Act
    let only_one = cli.run(&["doc", "diff", &name]).await;
    cli.run(&["doc", "revise", &name, "--file", &file(&dir, "two.md", DIFF_SECOND)?])
        .await;
    let missing = cli.run(&["doc", "diff", &name, "--to", "7"]).await;

    // Assert
    expect_that!(only_one.exited(0), eq(false));
    expect_that!(
        only_one.stderr,
        contains_substring("from must be a version older than to")
    );
    expect_that!(missing.exited(4), eq(true));
    expect_that!(missing.stderr, contains_substring(format!("{name} v7")));
    Ok(())
}

/// A server with Ada, her CLI in a run on an item, with `work` as its working directory, and the item's key.
async fn with_item_in_a_run(work: &std::path::Path) -> Result<(TestServer, TestCli, String)> {
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let item = key(&items[0])?.to_owned();
    let cli = cli_in_a_run(&server, &ada, &item, work).await?;
    Ok((server, cli, item))
}

#[gtest]
#[tokio::test]
async fn in_a_run_doc_add_and_revise_read_only_a_file_under_the_working_directory() -> Result<()> {
    // Arrange
    let work = tempfile::tempdir()?;
    let elsewhere = tempfile::tempdir()?;
    let outside = file(&elsewhere, "plan.md", FIRST)?;
    std::fs::write(work.path().join("plan.md"), FIRST)?;
    let inside = "plan.md";
    let (_server, cli, item) = with_item_in_a_run(work.path()).await?;

    // Act
    let refused_add = cli.run(&["doc", "add", &item, "--file", &outside]).await;
    let added = cli.run(&["doc", "add", &item, "--file", inside]).await;
    let refused_revise = cli
        .run(&["doc", "revise", &format!("{item}.d1"), "--file", &outside])
        .await;

    // Assert
    expect_that!(refused_add.exited(2), eq(true));
    expect_that!(refused_add.stderr, contains_substring("working directory"));
    expect_that!(added.exited(0), eq(true));
    expect_that!(refused_revise.exited(2), eq(true));
    expect_that!(refused_revise.stderr, contains_substring("working directory"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn in_a_run_an_image_outside_the_working_directory_is_refused_and_one_inside_is_uploaded() -> Result<()> {
    // Arrange
    let outer = tempfile::tempdir()?;
    let work = outer.path().join("work");
    std::fs::create_dir(&work)?;
    std::fs::write(outer.path().join("secret.png"), PNG)?;
    std::fs::write(work.join("mockup.png"), PNG)?;
    let absolute = outer.path().join("secret.png").display().to_string();
    let (_server, cli, item) = with_item_in_a_run(&work).await?;
    let escaping = work.join("escaping.md");
    std::fs::write(&escaping, "# Plan\n\n![a](../secret.png)\n")?;
    let named = work.join("named.md");
    std::fs::write(&named, format!("# Plan\n\n![a]({absolute})\n"))?;
    let fine = work.join("fine.md");
    std::fs::write(&fine, "# Plan\n\n![a](mockup.png)\n")?;
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();

    // Act
    let by_parent = cli.run(&["doc", "add", &item, "--file", &path(&escaping)]).await;
    let by_absolute = cli.run(&["doc", "add", &item, "--file", &path(&named)]).await;
    let listed = cli.run(&["doc", "list", &item, "--quiet"]).await;
    let inside = cli.run(&["doc", "add", &item, "--file", &path(&fine)]).await;

    // Assert
    expect_that!(by_parent.exited(2), eq(true));
    expect_that!(by_parent.stderr, contains_substring("../secret.png"));
    expect_that!(by_parent.stderr, contains_substring("working directory"));
    expect_that!(by_absolute.exited(2), eq(true));
    expect_that!(by_absolute.stderr, contains_substring(absolute.clone()));
    expect_that!(listed.stdout, eq(""));
    expect_that!(inside.exited(0), eq(true));
    Ok(())
}
