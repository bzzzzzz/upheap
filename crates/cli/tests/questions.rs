//! `upheap question ask | request | review | propose-done` and the Questions section of `upheap item show`.

mod common;

use anyhow::Result;
use common::{HEAP, TestCli, TestServer, TestUser, ada_with_items, cli_in_heap, key};
use googletest::prelude::*;
use serde_json::{Value, json};

/// A server with Ada and her items, the first of which is a task with two steps. Returns the first item's key too.
async fn with_task() -> Result<(TestServer, TestUser, Vec<Value>, String)> {
    let server = TestServer::start().await?;
    let (ada, items) = ada_with_items(&server).await?;
    let task = key(&items[0])?.to_owned();
    server.edit_item(&ada, HEAP, &task, json!({ "kind": "task" })).await?;
    for title in ["One", "Two"] {
        server
            .send(
                &ada,
                "POST",
                &format!("/teams/ada/heaps/personal/items/{task}/steps"),
                Some(json!({ "title": title })),
            )
            .await?;
    }
    Ok((server, ada, items, task))
}

/// Replies to question `number` of `task` through the API.
async fn reply(server: &TestServer, user: &TestUser, task: &str, number: u32, reply: Value) -> Result<Value> {
    server
        .send_with(
            user,
            "PATCH",
            &format!("/teams/ada/heaps/personal/items/{task}/questions/{number}"),
            Some(json!({ "reply": reply })),
            &[("if-match", "1")],
        )
        .await
}

#[gtest]
#[tokio::test]
async fn question_ask_says_what_it_asked_and_prints_its_name_with_quiet() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let human = cli.run(&["question", "ask", &task, "Which CA?"]).await;
    let quiet = cli
        .run(&["question", "ask", &task, "And the key size?", "--quiet"])
        .await;
    let json = cli.run(&["question", "ask", &task, "Anything else?", "--json"]).await;

    // Assert
    expect_that!(human.stdout, eq(&format!("Asked {task}.q1: Which CA?\n")));
    expect_that!(human.stderr, eq(""));
    expect_that!(human.exited(0), eq(true));
    expect_that!(quiet.stdout, eq(&format!("{task}.q2\n")));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["questions"][2]["text"], eq("Anything else?"));
    expect_that!(body["questions"][2]["number"], eq(3));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_ask_takes_choices_many_and_a_step_by_name_or_number() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let one = cli
        .run(&[
            "question",
            "ask",
            &task,
            "Which CA?",
            "--choice",
            "Internal",
            "--choice",
            "Let's Encrypt",
            "--step",
            &format!("{task}.2"),
        ])
        .await;
    let many = cli
        .run(&[
            "question",
            "ask",
            &task,
            "Which hosts?",
            "--choice",
            "a",
            "--choice",
            "b",
            "--choice",
            "c",
            "--many",
            "--step",
            "1",
        ])
        .await;

    // Assert
    expect_that!(one.exited(0), eq(true));
    expect_that!(many.exited(0), eq(true));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(
        read["questions"][0]["choices"],
        eq(&json!(["Internal", "Let's Encrypt"]))
    );
    expect_that!(read["questions"][0]["many"], eq(false));
    expect_that!(read["questions"][0]["step"], eq(2));
    expect_that!(read["questions"][1]["choices"], eq(&json!(["a", "b", "c"])));
    expect_that!(read["questions"][1]["many"], eq(true));
    expect_that!(read["questions"][1]["step"], eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_ask_reads_the_details_from_a_file_or_stdin() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("details.txt");
    std::fs::write(&path, "Internal or public\n")?;
    let path = path.to_string_lossy().into_owned();

    // Act
    let from_file = cli
        .run(&["question", "ask", &task, "From a file", "--details-file", &path])
        .await;
    cli.stdin = b"From stdin\nsecond line\n".to_vec();
    let from_stdin = cli
        .run(&["question", "ask", &task, "From stdin", "--details-file", "-"])
        .await;

    // Assert
    expect_that!(from_file.exited(0), eq(true));
    expect_that!(from_stdin.exited(0), eq(true));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["details"], eq("Internal or public"));
    expect_that!(read["questions"][1]["details"], eq("From stdin\nsecond line"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_request_says_what_it_requested() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let human = cli
        .run(&["question", "request", &task, "Put a staging token in the vault."])
        .await;
    let quiet = cli.run(&["question", "request", &task, "And another", "--quiet"]).await;

    // Assert
    expect_that!(
        human.stdout,
        eq(&format!("Requested {task}.q1: Put a staging token in the vault.\n"))
    );
    expect_that!(human.exited(0), eq(true));
    expect_that!(quiet.stdout, eq(&format!("{task}.q2\n")));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["kind"], eq("request"));
    expect_that!(read["questions"][0]["choices"], eq(&json!(["Done", "Can't be done"])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn many_without_a_choice_is_a_usage_error() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let refused = cli.run(&["question", "ask", &task, "Which?", "--many"]).await;

    // Assert
    expect_that!(refused.exited(2), eq(true));
    expect_that!(refused.stderr, contains_substring("--choice"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_step_the_item_does_not_have_shows_the_servers_refusal() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let unknown = cli
        .run(&["question", "ask", &task, "Which?", "--step", &format!("{task}.9")])
        .await;
    let elsewhere = cli
        .run(&["question", "ask", &task, "Which?", "--step", "zzzzz.1"])
        .await;

    // Assert
    expect_that!(unknown.exited(3), eq(true));
    expect_that!(unknown.stderr, contains_substring("step"));
    expect_that!(elsewhere.exited(2), eq(true));
    expect_that!(elsewhere.stderr, contains_substring("another item"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn asking_on_a_closed_item_says_to_reopen_it_and_an_unknown_item_points_to_the_list() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let fresh = server.read_item(&ada, HEAP, &task).await?;
    server.set_state(&ada, HEAP, &fresh, "done").await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let closed = cli.run(&["question", "ask", &task, "Still there?"]).await;
    let unknown = cli.run(&["question", "ask", "zzzzz", "Anyone?"]).await;

    // Assert
    expect_that!(closed.exited(3), eq(true));
    expect_that!(closed.stderr, contains_substring("upheap item reopen"));
    expect_that!(unknown.exited(4), eq(true));
    expect_that!(unknown.stderr, contains_substring("upheap item list"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_show_lists_the_questions_open_and_answered_aligned() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.stdin = b"Internal or public\n\tthe tab\n".to_vec();
    cli.run(&[
        "question",
        "ask",
        &task,
        "Which CA?",
        "--choice",
        "Internal",
        "--choice",
        "Let's Encrypt",
        "--step",
        "2",
        "--details-file",
        "-",
    ])
    .await;
    cli.stdin = Vec::new();
    cli.run(&["question", "request", &task, "Put a staging token in the vault."])
        .await;
    cli.run(&[
        "question",
        "ask",
        &task,
        "Which hosts?",
        "--choice",
        "a",
        "--choice",
        "b",
        "--many",
    ])
    .await;
    cli.run(&["question", "ask", &task, "Why?"]).await;
    reply(
        &server,
        &ada,
        &task,
        2,
        json!({ "picked": [0], "comment": "Token is in the vault." }),
    )
    .await?;
    reply(&server, &ada, &task, 3, json!({ "picked": [1, 0] })).await?;
    reply(
        &server,
        &ada,
        &task,
        4,
        json!({ "comment": "Because\r\n\tof the\nrules" }),
    )
    .await?;

    // Act
    let shown = cli.run(&["item", "show", &task]).await;
    let json = cli.run(&["item", "show", &task, "--json"]).await;

    // Assert
    expect_that!(
        shown.stdout,
        ends_with(format!(
            "\nQuestions\n\
             \x20 {task}.q1  Question · open · step {task}.2\n\
             \x20           Which CA?\n\
             \x20             Internal or public\n\
             \x20                 the tab\n\
             \x20           Choices (pick one): Internal · Let's Encrypt\n\
             \x20 {task}.q2  Request · answered\n\
             \x20           Put a staging token in the vault.\n\
             \x20           → Done \"Token is in the vault.\"\n\
             \x20 {task}.q3  Question · answered\n\
             \x20           Which hosts?\n\
             \x20           Choices (pick any): a · b\n\
             \x20           → a, b\n\
             \x20 {task}.q4  Question · answered\n\
             \x20           Why?\n\
             \x20           →\n\
             \x20             Because\n\
             \x20                 of the\n\
             \x20             rules\n"
        ))
    );
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["questions"][1]["reply"]["picked"], eq(&json!([0])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_show_has_no_questions_section_for_an_item_without_questions() -> Result<()> {
    // Arrange
    let (server, ada, items, _) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let shown = cli.run(&["item", "show", key(&items[1])?]).await;

    // Assert
    expect_that!(shown.stdout, not(contains_substring("Questions")));
    Ok(())
}

/// Asks a question with `choices` (free text when empty) through the CLI.
async fn ask(cli: &TestCli, task: &str, text: &str, choices: &[&str], many: bool) {
    let mut args = vec!["question", "ask", task, text];
    for choice in choices {
        args.extend(["--choice", choice]);
    }
    if many {
        args.push("--many");
    }
    assert!(cli.run(&args).await.exited(0));
}

#[gtest]
#[tokio::test]
async fn question_reply_picks_by_label_ignoring_case_and_item_show_reads_it_back() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;

    // Act
    let replied = cli
        .run(&["question", "reply", &format!("{task}.q1"), "--pick", "let's ENCRYPT"])
        .await;
    let shown = cli.run(&["item", "show", &task]).await;

    // Assert
    expect_that!(replied.stdout, eq(&format!("Replied to {task}.q1: Which CA?\n")));
    expect_that!(replied.stderr, eq(""));
    expect_that!(replied.exited(0), eq(true));
    expect_that!(shown.stdout, contains_substring("Question · answered"));
    expect_that!(shown.stdout, contains_substring("→ Let's Encrypt"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_picks_by_number_and_many_picks_and_json_prints_the_item() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;
    ask(&cli, &task, "Which hosts?", &["a", "b", "c"], true).await;

    // Act
    let by_number = cli
        .run(&["question", "reply", &format!("{task}.q1"), "--pick", "2", "--quiet"])
        .await;
    let many = cli
        .run(&[
            "question",
            "reply",
            &format!("{task}.q2"),
            "--pick",
            "c",
            "--pick",
            "1",
            "--pick",
            "C",
            "--json",
        ])
        .await;

    // Assert
    expect_that!(by_number.stdout, eq(""));
    expect_that!(by_number.exited(0), eq(true));
    let body: Value = serde_json::from_str(&many.stdout)?;
    expect_that!(body["key"], eq(&task));
    expect_that!(body["questions"][1]["reply"]["picked"], eq(&json!([0, 2])));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["reply"]["picked"], eq(&json!([1])));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_to_a_request_takes_done_and_a_comment() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    cli.run(&["question", "request", &task, "Put a token in the vault."])
        .await;
    cli.run(&["question", "request", &task, "Open the port."]).await;

    // Act
    let done = cli
        .run(&[
            "question",
            "reply",
            &format!("{task}.q1"),
            "--pick",
            "done",
            "--comment",
            "Put it in.",
        ])
        .await;
    let refused = cli
        .run(&["question", "reply", &format!("{task}.q2"), "--pick", "can't be done"])
        .await;

    // Assert
    expect_that!(done.exited(0), eq(true));
    expect_that!(refused.exited(0), eq(true));
    let shown = cli.run(&["item", "show", &task]).await;
    expect_that!(shown.stdout, contains_substring("→ Done \"Put it in.\""));
    expect_that!(shown.stdout, contains_substring("→ Can't be done"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_reads_the_comment_from_a_file_or_stdin() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Why?", &[], false).await;
    ask(&cli, &task, "And why not?", &[], false).await;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("comment.txt");
    std::fs::write(&path, "Because of the rules\n")?;
    let path = path.to_string_lossy().into_owned();

    // Act
    let from_file = cli
        .run(&[
            "question",
            "reply",
            &format!("{task}.q1"),
            "--comment-file",
            &path,
            "--quiet",
        ])
        .await;
    cli.stdin = b"From stdin\nsecond line\n".to_vec();
    let from_stdin = cli
        .run(&["question", "reply", &format!("{task}.q2"), "--comment", "-", "--quiet"])
        .await;

    // Assert
    expect_that!(from_file.stdout, eq(""));
    expect_that!(from_file.exited(0), eq(true));
    expect_that!(from_stdin.stdout, eq(""));
    expect_that!(from_stdin.exited(0), eq(true));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["reply"]["comment"], eq("Because of the rules"));
    expect_that!(read["questions"][1]["reply"]["comment"], eq("From stdin\nsecond line"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_without_a_pick_or_a_comment_is_a_usage_error_and_sends_nothing() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Why?", &[], false).await;

    // Act
    let run = cli.run(&["question", "reply", &format!("{task}.q1")]).await;

    // Assert
    expect_that!(run.exited(2), eq(true));
    expect_that!(run.stderr, contains_substring("--pick"));
    expect_that!(run.stderr, contains_substring("--comment"));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["state"], eq("open"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_with_an_unknown_pick_lists_the_choices_and_free_text_takes_no_pick() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;
    ask(&cli, &task, "Why?", &[], false).await;

    // Act
    let unknown = cli
        .run(&["question", "reply", &format!("{task}.q1"), "--pick", "maybe"])
        .await;
    let free_text = cli
        .run(&["question", "reply", &format!("{task}.q2"), "--pick", "1"])
        .await;

    // Assert
    expect_that!(unknown.exited(3), eq(true));
    expect_that!(
        unknown.stderr,
        contains_substring(format!(
            "{task}.q1 has no choice `maybe`; its choices: Internal, Let's Encrypt"
        ))
    );
    expect_that!(free_text.exited(3), eq(true));
    expect_that!(
        free_text.stderr,
        contains_substring(format!("{task}.q2 takes a free-text reply: give --comment, not --pick"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_to_a_question_the_item_does_not_have_points_to_item_show() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let run = cli
        .run(&["question", "reply", &format!("{task}.q7"), "--comment", "Hi"])
        .await;

    // Assert
    expect_that!(run.exited(4), eq(true));
    expect_that!(run.stderr, contains_substring(format!("no question `{task}.q7`")));
    expect_that!(
        run.stderr,
        contains_substring(format!("`upheap item show {task}` lists its questions"))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_to_an_answered_question_changes_the_reply() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Why?", &[], false).await;
    reply(&server, &ada, &task, 1, json!({ "comment": "First" })).await?;

    // Act
    let run = cli
        .run(&[
            "question",
            "reply",
            &format!("{task}.q1"),
            "--comment",
            "Second",
            "--change",
        ])
        .await;

    // Assert
    expect_that!(run.exited(0), eq(true));
    expect_that!(run.stdout, eq(&format!("Changed the reply to {task}.q1: Why?\n")));
    let read = server.read_item(&ada, HEAP, &task).await?;
    expect_that!(read["questions"][0]["reply"]["comment"], eq("Second"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_with_a_malformed_name_is_a_usage_error() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let no_q = cli
        .run(&["question", "reply", &format!("{task}.2"), "--comment", "Hi"])
        .await;
    let zero = cli
        .run(&["question", "reply", &format!("{task}.q0"), "--comment", "Hi"])
        .await;

    // Assert
    expect_that!(no_q.exited(2), eq(true));
    expect_that!(no_q.stderr, contains_substring("isn't a question"));
    expect_that!(zero.exited(2), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_on_a_closed_item_or_after_reopening_says_the_question_was_withdrawn() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;
    cli.run(&["item", "done", &task]).await;
    let name = format!("{task}.q1");

    // Act
    let closed = cli.run(&["question", "reply", &name, "--pick", "1"]).await;
    cli.run(&["item", "reopen", &task]).await;
    let reopened = cli.run(&["question", "reply", &name, "--pick", "1"]).await;

    // Assert
    for run in [closed, reopened] {
        expect_that!(run.exited(3), eq(true));
        expect_that!(
            run.stderr,
            contains_substring(format!("{name} was withdrawn, so there is nothing to reply to"))
        );
        expect_that!(run.stderr, not(contains_substring("reopen")));
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn repeating_a_reply_is_safe_and_another_reply_needs_change() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which hosts?", &["a", "b", "c"], true).await;
    let name = format!("{task}.q1");
    cli.run(&[
        "question",
        "reply",
        &name,
        "--pick",
        "a",
        "--pick",
        "c",
        "--comment",
        "Both.",
    ])
    .await;

    // Act
    let same = cli
        .run(&[
            "question",
            "reply",
            &name,
            "--pick",
            "3",
            "--pick",
            "A",
            "--comment",
            " Both. ",
        ])
        .await;
    let quiet = cli
        .run(&[
            "question",
            "reply",
            &name,
            "--pick",
            "a",
            "--pick",
            "c",
            "--comment",
            "Both.",
            "-q",
        ])
        .await;
    let json = cli
        .run(&[
            "question",
            "reply",
            &name,
            "--pick",
            "a",
            "--pick",
            "c",
            "--comment",
            "Both.",
            "--json",
        ])
        .await;
    let other = cli.run(&["question", "reply", &name, "--pick", "b"]).await;
    let kept = server.read_item(&ada, HEAP, &task).await?;
    let changed = cli.run(&["question", "reply", &name, "--pick", "b", "--change"]).await;

    // Assert
    expect_that!(same.stdout, eq(&format!("{name} is already answered with that.\n")));
    expect_that!(same.exited(0), eq(true));
    expect_that!(quiet.stdout, eq(""));
    expect_that!(quiet.exited(0), eq(true));
    let body: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(body["questions"][0]["state"], eq("answered"));
    expect_that!(other.exited(3), eq(true));
    expect_that!(other.stderr, contains_substring("add --change to replace it"));
    expect_that!(kept["questions"][0]["reply"]["comment"], eq("Both."));
    expect_that!(changed.exited(0), eq(true));
    expect_that!(changed.stdout, contains_substring("Changed the reply to"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_reply_to_a_choice_question_without_a_pick_lists_the_choices() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;

    // Act
    let run = cli
        .run(&["question", "reply", &format!("{task}.q1"), "--comment", "Whatever"])
        .await;

    // Assert
    expect_that!(run.exited(3), eq(true));
    expect_that!(
        run.stderr,
        contains_substring(format!(
            "{task}.q1 takes a pick: give --pick with one of: Internal, Let's Encrypt"
        ))
    );
    Ok(())
}

const PR: &str = "https://example.com/pull/7";

/// A task with two steps, defined and sent to an agent, so its turn goes to done, and a run claimed on it. Returns the
/// server, Ada, a CLI that runs inside the run, and the task's key.
async fn task_in_a_done_run() -> Result<(TestServer, TestUser, TestCli, String)> {
    let (server, ada, _, task) = with_task().await?;
    server
        .edit_item(
            &ada,
            HEAP,
            &task,
            json!({ "description": "Done when: the fence is painted.", "stage": "defined" }),
        )
        .await?;
    server
        .send(
            &ada,
            "POST",
            &format!("/teams/ada/heaps/personal/items/{task}/turn"),
            Some(json!({ "accept_heap": true, "reach": "one" })),
        )
        .await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.run(&["work", "accept", HEAP]).await;
    let claimed = cli.run(&["work", "claim", "--quiet"]).await;
    cli.env.run = Some(claimed.stdout.trim().to_owned());
    Ok((server, ada, cli, task))
}

#[gtest]
#[tokio::test]
async fn question_review_says_the_round_and_a_second_ask_of_a_piece_waits() -> Result<()> {
    // Arrange
    let (_server, _ada, cli, task) = task_in_a_done_run().await?;

    // Act
    let human = cli.run(&["question", "review", &task, PR, "The fence, painted"]).await;
    let quiet = cli
        .run(&[
            "question", "review", &task, PR, "Gate too", "--piece", "the gate", "--quiet",
        ])
        .await;
    let again = cli.run(&["question", "review", &task, PR, "Same piece"]).await;

    // Assert
    expect_that!(
        human.stdout,
        eq(&format!("Asked for review {task}.q1 (round 1 of {PR}).\n"))
    );
    expect_that!(human.exited(0), eq(true));
    expect_that!(quiet.stdout, eq(&format!("{task}.q2\n")));
    expect_that!(again.exited(3), eq(true));
    expect_that!(again.stderr, contains_substring("(review_open)"));
    expect_that!(
        again.stderr,
        contains_substring("hint: Wait for the person's reply to that review.")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn propose_done_is_refused_naming_what_is_left_and_then_closes_the_task_when_agreed() -> Result<()> {
    // Arrange
    let (server, ada, cli, task) = task_in_a_done_run().await?;

    // Act
    let refused = cli.run(&["question", "propose-done", &task, "Painted"]).await;
    let ticked = [
        cli.run(&["step", "tick", &format!("{task}.1")]).await,
        cli.run(&["step", "tick", &format!("{task}.2")]).await,
    ];
    let proposed = cli.run(&["question", "propose-done", &task, "Painted"]).await;
    let done = cli.run(&["item", "done", &task]).await;
    let mut person = cli_in_heap(&server, &ada).await?;
    person.env.run = None;
    let shown = person.run(&["item", "show", &task]).await;
    let agreed = person
        .run(&["question", "reply", &format!("{task}.q1"), "--pick", "close as done"])
        .await;
    let item = server.read_item(&ada, HEAP, &task).await?;

    // Assert
    expect_that!(refused.exited(3), eq(true));
    expect_that!(refused.stderr, contains_substring("2 open steps"));
    expect_that!(
        refused.stderr,
        contains_substring("hint: Finish what it names, then propose again.")
    );
    expect_that!(ticked.iter().all(|t| t.exited(0)), eq(true));
    expect_that!(proposed.stdout, eq(&format!("Proposed closing {task} ({task}.q1).\n")));
    expect_that!(done.exited(3), eq(true));
    expect_that!(done.stderr, contains_substring("propose-done"));
    expect_that!(shown.stdout, contains_substring("Done proposal · open"));
    expect_that!(agreed.exited(0), eq(true));
    expect_that!(item["state"], eq("done"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_review_or_proposal_outside_a_run_is_refused_with_a_hint() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let review = cli.run(&["question", "review", &task, PR, "x"]).await;
    let proposal = cli.run(&["question", "propose-done", &task, "x"]).await;

    // Assert
    for refused in [&review, &proposal] {
        expect_that!(refused.exited(3), eq(true));
        expect_that!(refused.stderr, contains_substring("(question_needs_do_turn)"));
        expect_that!(
            refused.stderr,
            contains_substring("hint: Only an agent doing a task asks for review or proposes closing.")
        );
    }
    Ok(())
}

#[gtest]
#[tokio::test]
async fn item_show_reads_a_review_by_round_and_outcome_and_a_proposal_by_agreement() -> Result<()> {
    // Arrange: one review changes asked then asked again, a second piece approved, and a proposal not yet.
    let (server, ada, cli, task) = task_in_a_done_run().await?;
    cli.run(&["question", "review", &task, PR, "First look"]).await;
    cli.run(&[
        "question",
        "review",
        &task,
        "https://example.com/pull/8",
        "Gate",
        "--piece",
        "the gate",
    ])
    .await;
    reply(
        &server,
        &ada,
        &task,
        1,
        json!({ "picked": [1], "comment": "Redo the corner." }),
    )
    .await?;
    reply(&server, &ada, &task, 2, json!({ "picked": [0] })).await?;
    cli.run(&["question", "review", &task, PR, "Second look"]).await;
    cli.run(&["step", "tick", &format!("{task}.1")]).await;
    cli.run(&["step", "tick", &format!("{task}.2")]).await;
    let person = cli_in_heap(&server, &ada).await?;

    // Act
    let shown = person.run(&["item", "show", &task]).await;

    // Assert
    expect_that!(
        shown.stdout,
        contains_substring(format!("{task}.q1  Review, round 1 · changes asked"))
    );
    expect_that!(
        shown.stdout,
        contains_substring(format!("{task}.q2  Review, round 1 · approved"))
    );
    expect_that!(
        shown.stdout,
        contains_substring(format!("{task}.q3  Review, round 2 · open"))
    );
    expect_that!(shown.stdout, contains_substring(PR));
    expect_that!(shown.stdout, contains_substring("Piece: the gate"));
    expect_that!(shown.stdout, contains_substring("→ Changes asked \"Redo the corner.\""));
    Ok(())
}

fn title(item: &Value) -> Result<&str> {
    item["title"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("an item without a title"))
}

#[gtest]
#[tokio::test]
async fn question_list_shows_each_question_with_how_to_reply_in_the_servers_order() -> Result<()> {
    // Arrange
    let (server, ada, items, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(
        &cli,
        &task,
        "Which CA do we use?",
        &["Internal", "Let's Encrypt"],
        false,
    )
    .await;
    ask(&cli, &task, "Which names?", &["a.example", "b.example"], true).await;
    ask(&cli, &task, "Anything else?", &[], false).await;
    let title = title(&items[0])?;

    // Act
    let outcome = cli.run(&["question", "list"]).await;

    // Assert
    let expected = format!(
        "ada/personal/{task}.q1  Question · {title}\n  Which CA do we use?\n  Pick one: 1 Internal · 2 Let's Encrypt\n\
         ada/personal/{task}.q2  Question · {title}\n  Which names?\n  Pick any: 1 a.example · 2 b.example\n\
         ada/personal/{task}.q3  Question · {title}\n  Anything else?\n  Free text: reply with --comment\n"
    );
    expect_that!(outcome.stdout, eq(&expected));
    expect_that!(outcome.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_list_shows_a_reviews_link_and_choices() -> Result<()> {
    // Arrange
    let (_server, _ada, cli, task) = task_in_a_done_run().await?;
    assert!(
        cli.run(&["question", "review", &task, PR, "Is the install right?"])
            .await
            .exited(0)
    );

    // Act
    let outcome = cli.run(&["question", "list"]).await;

    // Assert
    expect_that!(
        outcome.stdout.as_str(),
        contains_substring(format!("ada/personal/{task}.q1  Review, round 1 · "))
    );
    expect_that!(
        outcome.stdout.as_str(),
        contains_substring(format!(
            "\n  {PR}\n  Is the install right?\n  Pick one: 1 Approved · 2 Changes asked\n"
        ))
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_list_quiet_prints_names_that_question_reply_takes_without_a_heap() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &["Internal", "Let's Encrypt"], false).await;
    let name = format!("ada/personal/{task}.q1");
    let no_heap = TestCli::signed_in(&server, &ada).await?;

    // Act
    let quiet = cli.run(&["question", "list", "-q"]).await;
    let replied = no_heap.run(&["question", "reply", &name, "--pick", "1"]).await;

    // Assert
    expect_that!(quiet.stdout, eq(&format!("{name}\n")));
    expect_that!(replied.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_list_json_prints_the_servers_body() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &[], false).await;

    // Act
    let outcome = cli.run(&["question", "list", "--json"]).await;

    // Assert
    let body: Value = serde_json::from_str(&outcome.stdout)?;
    expect_that!(body["rows"][0]["question"]["number"], eq(1));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_list_says_when_nothing_waits() -> Result<()> {
    // Arrange
    let (server, ada, _, _) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let outcome = cli.run(&["question", "list"]).await;

    // Assert
    expect_that!(outcome.stdout, eq("Nothing waits for you.\n"));
    expect_that!(outcome.exited(0), eq(true));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn question_list_with_a_heap_keeps_only_that_heaps_questions() -> Result<()> {
    // Arrange
    let (server, ada, _, task) = with_task().await?;
    let cli = cli_in_heap(&server, &ada).await?;
    ask(&cli, &task, "Which CA?", &[], false).await;

    server
        .send(&ada, "POST", "/teams/ada/heaps", Some(json!({ "name": "Ops" })))
        .await?;
    let ops = server
        .add_item(&ada, "ada/ops", json!({ "title": "Patch the hosts" }))
        .await?;
    let ops_key = key(&ops)?.to_owned();
    cli.run(&["question", "ask", &format!("ada/ops/{ops_key}"), "Which hosts?"])
        .await;

    // Act
    let all = cli.run(&["question", "list", "-q"]).await;
    let here = cli.run(&["question", "list", "--heap", "ada/personal", "-q"]).await;
    let bare = cli.run(&["question", "list", "--heap", "ops", "-q"]).await;
    let unknown = cli.run(&["question", "list", "--heap", "ada/opps"]).await;
    cli.run(&[
        "question",
        "reply",
        &format!("ada/ops/{ops_key}.q1"),
        "--comment",
        "All",
    ])
    .await;
    let emptied = cli.run(&["question", "list", "--heap", "ada/ops"]).await;

    // Assert: the default heap, ada/personal, doesn't narrow the list.
    expect_that!(all.stdout, contains_substring(format!("ada/personal/{task}.q1\n")));
    expect_that!(all.stdout, contains_substring(format!("ada/ops/{ops_key}.q1\n")));
    expect_that!(here.stdout, eq(&format!("ada/personal/{task}.q1\n")));
    expect_that!(bare.stdout, eq(&format!("ada/ops/{ops_key}.q1\n")));
    expect_that!(unknown.exited(3), eq(true));
    expect_that!(unknown.stderr, contains_substring("you have no heap `ada/opps`"));
    expect_that!(emptied.stdout, eq("Nothing waits for you in ada/ops.\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_document_review_is_asked_commented_on_and_answered_with_changes_requested() -> Result<()> {
    // Arrange
    let (server, ada, mut cli, task) = task_in_a_done_run().await?;
    let dir = tempfile::tempdir()?;
    cli.env.working_dir = Some(dir.path().to_path_buf());
    let path = dir.path().join("plan.md");
    std::fs::write(&path, "# The plan\n\nPaint the fence.\n")?;
    let path = path.to_string_lossy().into_owned();
    let name = format!("{task}.d1");
    cli.run(&["doc", "add", &task, "--file", &path]).await;

    // Act
    let asked = cli.run(&["question", "doc-review", &name, "The plan"]).await;
    let again = cli.run(&["question", "doc-review", &name, "The plan again"]).await;
    let waiting = cli.run(&["question", "list"]).await;
    let shown = cli.run(&["doc", "show", &name, "--json"]).await;
    let version: Value = serde_json::from_str(&shown.stdout)?;
    let block = version["blocks"][1]["key"].as_str().unwrap_or_default().to_owned();
    let comments = format!("/teams/ada/heaps/personal/items/{task}/documents/1/comments");
    server
        .send(
            &ada,
            "POST",
            &comments,
            Some(json!({ "body": "Which fence?", "block": block })),
        )
        .await?;
    reply(
        &server,
        &ada,
        &task,
        1,
        json!({ "picked": [1], "comment": "Say which fence" }),
    )
    .await?;
    let item = cli.run(&["item", "show", &task]).await;
    let read = cli.run(&["doc", "comments", &name]).await;
    let pointing = cli
        .run(&["question", "ask", &task, "Is the date right?", "--document", &name])
        .await;
    let other = cli
        .run(&["question", "ask", &task, "Elsewhere?", "--document", "zzzzz.d1"])
        .await;
    let listed = cli.run(&["item", "show", &task]).await;

    // Assert
    expect_that!(
        asked.stdout,
        eq(&format!("Asked for review {task}.q1 (round 1 of {name}).\n"))
    );
    expect_that!(again.exited(3), eq(true));
    expect_that!(again.stderr, contains_substring("(review_open)"));
    expect_that!(
        waiting.stdout,
        contains_substring(format!(
            "Answer on the document's page: http://localhost/h/ada/personal/{task}/d1"
        ))
    );
    expect_that!(waiting.stdout, not(contains_substring("Pick one")));
    expect_that!(item.stdout, contains_substring("Document review"));
    expect_that!(
        item.stdout,
        contains_substring(format!("document {name} · v1, round 1"))
    );
    expect_that!(item.stdout, contains_substring("changes asked"));
    // The CLI is in a run, so the reply is marked as the person's.
    expect_that!(
        item.stdout,
        contains_substring("→ (the person) Request changes \"Say which fence\"")
    );
    expect_that!(read.stdout, contains_substring("Which fence?"));
    expect_that!(pointing.exited(0), eq(true));
    expect_that!(other.exited(2), eq(true));
    expect_that!(listed.stdout, contains_substring(format!("document {name}\n")));
    Ok(())
}
