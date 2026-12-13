//! `upheap item add`: the flags, where the item landed, and what a refusal leaves behind (nothing).

mod common;

use anyhow::{Context, Result};
use common::{HEAP, TestServer, ada_with_items, cli_in_heap, key};
use googletest::prelude::*;
use serde_json::Value;

/// The key in `Added "<title>" (<key>), now …`.
fn added_key(stdout: &str) -> Option<&str> {
    stdout.split_once(" (")?.1.split_once(')').map(|(key, _)| key)
}

async fn item_count(server: &TestServer, ada: &common::TestUser) -> Result<usize> {
    let list = server.send(ada, "GET", "/teams/ada/heaps/personal/items", None).await?;
    Ok(list["ranked"].as_array().context("ranked")?.len() + list["pinned"].as_array().context("pinned")?.len())
}

#[gtest]
#[tokio::test]
async fn item_add_creates_the_item_and_says_where_it_landed() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let added = cli
        .run(&[
            "item",
            "add",
            "Rotate certs",
            "--effort",
            "s",
            "--impact",
            "l",
            "--need",
            "critical",
            "--due",
            "2027-03-12",
            "--tag",
            "infra",
        ])
        .await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq(""));
    expect_that!(added.stdout, starts_with("Added \"Rotate certs\" ("));
    expect_that!(added.stdout, ends_with(" of 4.\n"));
    expect_that!(added.stdout, contains_substring("), now "));
    let new_key = added_key(&added.stdout).context("a key in the output")?;
    expect_that!(items.iter().any(|item| key(item).ok() == Some(new_key)), eq(false));
    let item = server.read_item(&ada, HEAP, new_key).await?;
    expect_that!(item["title"], eq("Rotate certs"));
    expect_that!(item["effort"], eq("s"));
    expect_that!(item["impact"], eq("l"));
    expect_that!(item["need"], eq("critical"));
    expect_that!(item["due"]["date"], eq("2027-03-12"));
    expect_that!(item["due"]["firm"], eq(true));
    expect_that!(item["tags"][0]["name"], eq("Infra"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_send_opens_a_turn_and_prints_it() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let added = cli
        .run(&[
            "item",
            "add",
            "Rotate certs",
            "--send",
            "--all-the-way",
            "--line",
            "Use the new CA.",
        ])
        .await;
    let refused = cli.run(&["item", "add", "Alone", "--all-the-way"]).await;
    let reminder = cli
        .run(&["item", "add", "Renew", "--reminder", "2027-03-12", "--send"])
        .await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    expect_that!(
        added.stdout,
        ends_with(" Turn: to defined, all the way. \"Use the new CA.\".\n")
    );
    let new_key = added_key(&added.stdout).context("a key in the output")?;
    let item = server.read_item(&ada, HEAP, new_key).await?;
    expect_that!(item["turn"]["reach"], eq("all_the_way"));
    expect_that!(item["turn"]["line"], eq("Use the new CA."));
    expect_that!(item["turn"]["source"], eq("go_ahead"));
    expect_that!(refused.exited(0), eq(false));
    expect_that!(reminder.exited(0), eq(false));
    expect_that!(item_count(&server, &ada).await?, eq(4));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_without_a_need_asks_for_nice_to_have() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli.run(&["item", "add", "Plain", "--quiet"]).await;

    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["need"], eq("nice_to_have"));
    expect_that!(item["effort"], eq(&Value::Null));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_takes_a_rough_due_time_by_its_label() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let added = cli.run(&["item", "add", "Soon", "--due", "Next-Week", "--quiet"]).await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["due"]["firm"], eq(false));
    expect_that!(item["due"]["label"], eq("next week"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_an_unknown_due_time_lists_the_choices_and_adds_nothing() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli.run(&["item", "add", "Never", "--due", "someday"]).await;

    expect_that!(added.exited(3), eq(true));
    expect_that!(added.stdout, eq(""));
    expect_that!(
        added.stderr,
        eq(
            "error: `someday` isn't a due time: give a date, YYYY-MM-DD, or one of: in a few days, next week, \
             in a few weeks, next month, in a few months\n"
        )
    );
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_an_unknown_tag_lists_the_heaps_tags_and_adds_nothing() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli.run(&["item", "add", "Never", "--tag", "Nope"]).await;

    expect_that!(added.exited(3), eq(true));
    expect_that!(
        added.stderr,
        eq(
            "error: ada/personal has no tag `Nope`; it has Infra\nhint: add it with `upheap tag add Nope --heap ada/personal`\n"
        )
    );
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

async fn tag_names(server: &TestServer, ada: &common::TestUser) -> Result<Vec<String>> {
    let list = server.send(ada, "GET", "/teams/ada/heaps/personal/tags", None).await?;
    Ok(list["tags"]
        .as_array()
        .context("tags")?
        .iter()
        .filter_map(|tag| tag["name"].as_str().map(str::to_owned))
        .collect())
}

#[gtest]
#[tokio::test]
async fn item_add_with_create_tags_adds_a_tag_the_heap_hasnt_got_once() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let added = cli
        .run(&[
            "item",
            "add",
            "Tagged",
            "--tag",
            "New-one",
            "--tag",
            "new-ONE",
            "--create-tags",
            "-q",
        ])
        .await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq("Added tag \"New-one\".\n"));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["tags"].as_array().map(Vec::len), some(eq(1)));
    expect_that!(item["tags"][0]["name"], eq("New-one"));
    expect_that!(
        tag_names(&server, &ada).await?,
        elements_are![eq("Infra"), eq("New-one")]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_create_tags_uses_a_tag_the_heap_has_and_adds_none() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli
        .run(&["item", "add", "Tagged", "--tag", "infra", "--create-tags", "-q"])
        .await;

    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq(""));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["tags"][0]["name"], eq("Infra"));
    expect_that!(tag_names(&server, &ada).await?, elements_are![eq("Infra")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_create_tags_uses_a_team_tag_and_adds_no_heap_tag() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    server
        .send(
            &ada,
            "POST",
            "/teams/ada/tags",
            Some(serde_json::json!({ "name": "Security" })),
        )
        .await?;

    let added = cli
        .run(&["item", "add", "Tagged", "--tag", "security", "--create-tags", "-q"])
        .await;

    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq(""));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["tags"][0]["name"], eq("Security"));
    expect_that!(tag_names(&server, &ada).await?, elements_are![eq("Infra")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_create_tags_refuses_a_bad_new_name_before_adding_any_tag() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let before = item_count(&server, &ada).await?;
    let too_long = "x".repeat(51);

    let added = cli
        .run(&[
            "item",
            "add",
            "Tagged",
            "--tag",
            "ok-one",
            "--tag",
            &too_long,
            "--create-tags",
        ])
        .await;

    expect_that!(added.exited(2), eq(true));
    expect_that!(added.stderr, contains_substring("can't be a tag"));
    expect_that!(tag_names(&server, &ada).await?, elements_are![eq("Infra")]);
    expect_that!(item_count(&server, &ada).await?, eq(before));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn create_tags_without_tag_is_a_usage_error() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli.run(&["item", "add", "Tagged", "--create-tags"]).await;

    expect_that!(added.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_quiet_is_the_key_and_json_is_the_created_item() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let quiet = cli.run(&["item", "add", "Quietly", "-q"]).await;
    let json = cli.run(&["item", "add", "Loudly", "--json"]).await;

    // Assert
    let quiet_key = quiet.stdout.strip_suffix('\n').context("a line")?;
    expect_that!(quiet_key.len(), eq(5));
    expect_that!(server.read_item(&ada, HEAP, quiet_key).await?["title"], eq("Quietly"));
    let created: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(created["title"], eq("Loudly"));
    let created_key = created["key"].as_str().context("a key")?;
    expect_that!(
        server.read_item(&ada, HEAP, created_key).await?["id"],
        eq(&created["id"])
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_task_adds_a_task_in_one_call() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let human = cli.run(&["item", "add", "Rotate certs", "--task"]).await;
    let quiet = cli.run(&["item", "add", "Quiet task", "--task", "-q"]).await;
    let json = cli.run(&["item", "add", "Json task", "--task", "--json"]).await;
    let note = cli.run(&["item", "add", "Just a note"]).await;

    // Assert
    expect_that!(human.exited(0), eq(true));
    expect_that!(human.stdout, starts_with("Added task \"Rotate certs\" ("));
    let human_key = added_key(&human.stdout).context("a key in the output")?;
    expect_that!(server.read_item(&ada, HEAP, human_key).await?["kind"], eq("task"));
    let quiet_key = quiet.stdout.strip_suffix('\n').context("a line")?;
    expect_that!(quiet_key.len(), eq(5));
    expect_that!(server.read_item(&ada, HEAP, quiet_key).await?["kind"], eq("task"));
    let created: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(created["kind"], eq("task"));
    expect_that!(created["version"], eq(1));
    expect_that!(note.stdout, starts_with("Added \"Just a note\" ("));
    let note_key = added_key(&note.stdout).context("a key in the output")?;
    expect_that!(server.read_item(&ada, HEAP, note_key).await?["kind"], eq("note"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_reads_a_description_from_stdin_without_its_last_newline() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.stdin = b"line one\nline two\n".to_vec();

    // Act
    let added = cli.run(&["item", "add", "Noted", "--description", "-", "-q"]).await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["description"], eq("line one\nline two"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_refuses_stdin_that_isnt_text() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.stdin = vec![0xff, 0xfe, b'\n'];

    let added = cli.run(&["item", "add", "Garbled", "--description", "-"]).await;

    expect_that!(added.exited(2), eq(true));
    expect_that!(
        added.stderr,
        starts_with("error: can't read stdin as text for --description -")
    );
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_sends_an_empty_title_and_the_server_refuses_it() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    let added = cli.run(&["item", "add", ""]).await;

    expect_that!(added.exited(3), eq(true));
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_needs_a_heap_and_refuses_json_with_quiet() -> Result<()> {
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = common::TestCli::signed_in(&server, &ada).await?;

    let no_heap = cli.run(&["item", "add", "Where?"]).await;
    let both = cli.run(&["item", "add", "Both", "--json", "--quiet"]).await;

    expect_that!(no_heap.exited(2), eq(true));
    expect_that!(both.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_sets_a_parameter_by_name_ignoring_case() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    server
        .add_parameter(&ada, "Area", &["Backend", "Frontend"], &[])
        .await?;

    let added = cli
        .run(&["item", "add", "Fix the API", "--parameter", "area=backend", "-q"])
        .await;

    expect_that!(added.exited(0), eq(true));
    let item = server.read_item(&ada, common::HEAP, added.stdout.trim()).await?;
    expect_that!(item["parameters"][0]["name"], eq("Area"));
    expect_that!(item["parameters"][0]["option"]["label"], eq("Backend"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_with_an_unknown_option_lists_the_parameters_options_and_adds_nothing() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    server
        .add_parameter(&ada, "Area", &["Backend", "Frontend"], &[])
        .await?;

    let added = cli.run(&["item", "add", "Never", "--parameter", "Area=Mobile"]).await;
    let malformed = cli.run(&["item", "add", "Never", "--parameter", "Area"]).await;

    expect_that!(added.exited(3), eq(true));
    expect_that!(
        added.stderr,
        eq("error: parameter `Area` in ada/personal has no option `Mobile`; it has Backend, Frontend\n")
    );
    expect_that!(malformed.exited(2), eq(true));
    expect_that!(
        malformed.stderr,
        contains_substring("--parameter takes NAME=OPTION, such as --parameter Area=Backend; got `Area`")
    );
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_takes_the_context_from_a_file_and_the_steps_in_order() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("context.md");
    std::fs::write(&file, "Why\n\nHow it goes\n")?;
    let file = file.to_str().context("a utf-8 path")?;

    // Act
    let added = cli
        .run(&[
            "item",
            "add",
            "Rotate certs",
            "--task",
            "--context-file",
            file,
            "--step",
            "Order",
            "--step",
            "Install",
        ])
        .await;

    // Assert
    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq(""));
    expect_that!(added.stdout, starts_with("Added task \"Rotate certs\" ("));
    expect_that!(added.stdout, contains_substring(") with 2 steps, now "));
    let new_key = added_key(&added.stdout).context("a key in the output")?;
    let item = server.read_item(&ada, HEAP, new_key).await?;
    expect_that!(item["kind"], eq("task"));
    expect_that!(item["description"], eq("Why\n\nHow it goes"));
    expect_that!(item["steps"][0]["title"], eq("Order"));
    expect_that!(item["steps"][1]["title"], eq("Install"));
    expect_that!(item["steps"].as_array().map(Vec::len), some(eq(2)));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_reads_the_context_from_stdin_for_a_note() -> Result<()> {
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.stdin = b"line one\nline two\n".to_vec();

    let added = cli.run(&["item", "add", "Noted", "--context-file", "-", "-q"]).await;

    expect_that!(added.exited(0), eq(true));
    let item = server.read_item(&ada, HEAP, added.stdout.trim()).await?;
    expect_that!(item["kind"], eq("note"));
    expect_that!(item["description"], eq("line one\nline two"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_json_prints_the_item_with_its_steps_and_quiet_the_key() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let json = cli
        .run(&[
            "item",
            "add",
            "Json task",
            "--task",
            "--step",
            "A",
            "--step",
            "B",
            "--json",
        ])
        .await;
    let quiet = cli
        .run(&["item", "add", "Quiet task", "--task", "--step", "A", "-q"])
        .await;

    // Assert
    expect_that!(json.exited(0), eq(true));
    let item: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(item["title"], eq("Json task"));
    expect_that!(item["steps"][0]["title"], eq("A"));
    expect_that!(item["steps"][1]["title"], eq("B"));
    expect_that!(quiet.exited(0), eq(true));
    let quiet_key = quiet.stdout.strip_suffix('\n').context("a line")?;
    expect_that!(quiet_key.len(), eq(5));
    expect_that!(
        server.read_item(&ada, HEAP, quiet_key).await?["steps"]
            .as_array()
            .map(Vec::len),
        some(eq(1))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_add_refuses_bad_step_and_context_flags_before_any_request() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _) = ada_with_items(&server).await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let long = "x".repeat(301);
    let mut many = vec!["item", "add", "Too many", "--task"];
    for _ in 0..101 {
        many.extend(["--step", "s"]);
    }

    // Act
    let without_task = cli.run(&["item", "add", "No task", "--step", "A"]).await;
    let with_description = cli
        .run(&["item", "add", "Both", "--description", "d", "--context-file", "f.md"])
        .await;
    let too_long = cli.run(&["item", "add", "Long", "--task", "--step", &long]).await;
    let blank = cli.run(&["item", "add", "Blank", "--task", "--step", " "]).await;
    let too_many = cli.run(&many).await;

    // Assert
    expect_that!(without_task.exited(2), eq(true));
    expect_that!(with_description.exited(2), eq(true));
    expect_that!(too_long.exited(2), eq(true));
    expect_that!(too_long.stderr, contains_substring("--step"));
    expect_that!(blank.exited(2), eq(true));
    expect_that!(too_many.exited(2), eq(true));
    expect_that!(too_many.stderr, contains_substring("at most 100 steps"));
    expect_that!(item_count(&server, &ada).await?, eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn adding_to_a_preparing_heap_your_agent_doesnt_take_work_from_warns_and_adds_it_unsent() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = common::cli_in_heap(&server, &ada).await?;
    common::change_heap(
        &server,
        &ada,
        common::HEAP,
        serde_json::json!({ "agents_prepare": true }),
    )
    .await?;

    // Act
    let added = cli.run(&["item", "add", "Rotate the certs"]).await;
    let quiet = cli.run(&["item", "add", "Another", "--quiet"]).await;
    let as_json = cli.run(&["item", "add", "A third", "--json"]).await;
    let sent = cli.run(&["item", "add", "A fourth", "--send"]).await;

    // Assert
    let warning = format!(
        "warning: not sent to an agent: your agent doesn't take work from {}\n",
        common::HEAP
    );
    expect_that!(added.exited(0), eq(true));
    expect_that!(added.stderr, eq(&warning));
    expect_that!(quiet.stderr, eq(&warning));
    expect_that!(as_json.stderr, eq(""));
    expect_that!(
        serde_json::from_str::<serde_json::Value>(&as_json.stdout)?["not_sent"],
        eq("heap_not_agents")
    );
    expect_that!(sent.exited(3), eq(true));
    expect_that!(
        sent.stderr,
        contains_substring(format!("hint: upheap work accept {}", common::HEAP))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn in_a_review_a_context_file_outside_the_working_directory_is_refused_and_nothing_is_added() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let (ada, _items) = ada_with_items(&server).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    let work = tempfile::tempdir()?;
    let elsewhere = tempfile::tempdir()?;
    let secret = elsewhere.path().join("secret.txt");
    std::fs::write(&secret, "hunter2\n")?;
    let secret = secret.to_string_lossy().into_owned();
    cli.env.review = Some("7a1f9c2e-0d0b-4f5e-9a39-6c1e5d2b8f40".to_owned());
    cli.env.working_dir = Some(work.path().to_path_buf());
    let before = item_count(&server, &ada).await?;

    // Act
    let refused = cli
        .run(&["item", "add", "Docs: leak", "--task", "--context-file", &secret])
        .await;

    // Assert
    expect_that!(refused.exited(2), eq(true));
    expect_that!(refused.stderr, contains_substring("working directory"));
    expect_that!(item_count(&server, &ada).await?, eq(before));
    Ok(())
}
