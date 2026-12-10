//! The CLI names its host: work commands send the host name as the agent, and the heap commands act on this host's
//! agent, or on the default heaps with `--default`.

mod common;

use anyhow::Result;
use cli::ToolReport;
use common::{HEAP, StandIn, TestCli, TestServer, TestUser, cli_in_heap, key, lines_with};
use googletest::prelude::*;
use serde_json::{Value, json};

const ONCE: &[&str] = &["work", "run", "--tool", "claude", "--no-review", "--once"];
const HOUSE: &str = "ada/house";

fn idle_agent() -> StandIn {
    StandIn::new(|_| async move { Ok(ToolReport::default()) })
}

/// Ada on a second machine called `host`, with no default heap.
async fn host(server: &TestServer, ada: &TestUser, name: &str) -> Result<TestCli> {
    let mut cli = TestCli::signed_in(server, ada).await?;
    cli.env.hostname = Some(name.to_owned());
    Ok(cli)
}

async fn add_house(server: &TestServer, ada: &TestUser) -> Result<()> {
    server
        .send(ada, "POST", "/teams/ada/heaps", Some(json!({ "name": "House" })))
        .await?;
    Ok(())
}

/// Puts `heap` among the own heaps of the agent called `name`.
async fn give_own(server: &TestServer, ada: &TestUser, heap: &str, name: &str) -> Result<()> {
    let (team, slug) = heap.split_once('/').unwrap_or_default();
    server
        .send(
            ada,
            "PUT",
            &format!("/teams/{team}/heaps/{slug}/agent?agent={name}"),
            None,
        )
        .await?;
    Ok(())
}

/// The heaps the agents of Ada have of their own, by agent name.
async fn own_heaps(server: &TestServer, ada: &TestUser) -> Result<Vec<(String, Vec<String>)>> {
    let agents = server.send(ada, "GET", "/me/agents", None).await?;
    Ok(agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|agent| {
            let heaps = agent["heaps"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|heap| {
                    format!(
                        "{}/{}",
                        heap["team_slug"].as_str().unwrap_or(""),
                        heap["slug"].as_str().unwrap_or("")
                    )
                })
                .collect();
            (agent["name"].as_str().unwrap_or("").to_owned(), heaps)
        })
        .collect())
}

#[gtest]
#[tokio::test]
async fn a_loop_started_with_a_heap_gives_the_host_its_own_heaps_and_not_the_default_ones() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let cli = cli_in_heap(&server, &ada).await?;

    // Act
    let looped = cli.run_work(ONCE, &idle_agent()).await;
    let own = cli.run(&["work", "heaps", "--quiet"]).await;
    let default = cli.run(&["work", "heaps", "--default", "--quiet"]).await;

    // Assert
    expect_that!(looped.exited(0), eq(true));
    expect_that!(
        lines_with(&looped.stdout, "Added"),
        elements_are![eq(&"Added Personal to ada-laptop's heaps.")]
    );
    expect_that!(own.stdout, eq("ada/personal\n"));
    expect_that!(default.stdout, eq(""));
    expect_that!(
        own_heaps(&server, &ada).await?,
        elements_are![eq(&("ada-laptop".to_owned(), vec!["ada/personal".to_owned()]))]
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_loop_with_no_heap_adds_the_default_heap_to_the_hosts_working_set() -> Result<()> {
    // Arrange: a fresh host, and the default heap Personal.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    add_house(&server, &ada).await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.env.heap = None;
    cli.run(&["heap", "use", "personal"]).await;

    // Act: first with no heaps of its own, then with House as its own.
    let fresh = cli.run_work(ONCE, &idle_agent()).await;
    let default = cli.run(&["work", "heaps", "--default", "--quiet"]).await;
    cli.run(&["work", "leave", "--default", "personal"]).await;
    give_own(&server, &ada, "ada/house", "ada-laptop").await?;
    let own = cli.run_work(ONCE, &idle_agent()).await;
    let default_after = cli.run(&["work", "heaps", "--default", "--quiet"]).await;
    let host_after = cli.run(&["work", "heaps", "--quiet"]).await;

    // Assert
    expect_that!(
        fresh.stdout,
        starts_with("Working in Personal with claude.\nAdded Personal to your default heaps.\n")
    );
    expect_that!(default.stdout, eq("ada/personal\n"));
    expect_that!(
        own.stdout,
        starts_with("Working in House and Personal with claude.\nAdded Personal to ada-laptop's heaps.\n")
    );
    expect_that!(default_after.stdout, eq(""));
    expect_that!(host_after.stdout, eq("ada/house\nada/personal\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn accept_and_leave_act_on_the_hosts_working_set_and_default_acts_on_the_default_heaps() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    add_house(&server, &ada).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;

    // Act: with no heaps of its own the host acts on the default heaps.
    let accepted_default = cli.run(&["work", "accept", "personal"]).await;
    let default_one = cli.run(&["work", "heaps", "--default", "--quiet"]).await;
    let left_default = cli.run(&["work", "leave", "personal"]).await;
    // With heaps of its own it acts on them, and --default on the default heaps.
    give_own(&server, &ada, "ada/personal", "ada-laptop").await?;
    let accepted_own = cli.run(&["work", "accept", "house"]).await;
    let accepted_own_again = cli.run(&["work", "accept", "house"]).await;
    let accepted_default_flag = cli.run(&["work", "accept", "--default", "house"]).await;
    let default_two = cli.run(&["work", "heaps", "--default", "--quiet"]).await;
    let own_two = cli.run(&["work", "heaps", "--quiet"]).await;
    let not_own = cli.run(&["work", "leave", "--default", "personal"]).await;
    let left_one = cli.run(&["work", "leave", "personal"]).await;
    let left_last = cli.run(&["work", "leave", "house"]).await;
    let left_default_flag = cli.run(&["work", "leave", "--default", "house"]).await;

    // Assert
    expect_that!(
        accepted_default.stdout,
        eq("Your default heaps now include Personal (ada/personal).\n")
    );
    expect_that!(default_one.stdout, eq("ada/personal\n"));
    expect_that!(
        left_default.stdout,
        eq("Your default heaps no longer include Personal (ada/personal).\n")
    );
    expect_that!(
        accepted_own.stdout,
        eq("ada-laptop now takes work from House (ada/house).\n")
    );
    expect_that!(
        accepted_own_again.stdout,
        eq("ada-laptop already takes work from House (ada/house).\n")
    );
    expect_that!(
        accepted_default_flag.stdout,
        eq("Your default heaps now include House (ada/house).\n")
    );
    expect_that!(default_two.stdout, eq("ada/house\n"));
    expect_that!(own_two.stdout, eq("ada/house\nada/personal\n"));
    expect_that!(
        not_own.stdout,
        eq("Your default heaps didn't include Personal (ada/personal).\n")
    );
    expect_that!(
        left_one.stdout,
        eq("ada-laptop no longer takes work from Personal (ada/personal).\n")
    );
    expect_that!(
        left_last.stdout,
        eq("ada-laptop no longer takes work from House (ada/house). It takes work from your default heaps again.\n")
    );
    expect_that!(
        left_default_flag.stdout,
        eq("Your default heaps no longer include House (ada/house).\n")
    );
    Ok(())
}

#[gtest]
#[tokio::test]
async fn work_heaps_says_whose_heaps_it_lists() -> Result<()> {
    // Arrange: the default heaps hold House, and the host will have Personal of its own.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    add_house(&server, &ada).await?;
    let cli = TestCli::signed_in(&server, &ada).await?;
    let empty = cli.run(&["work", "heaps", "--default"]).await;
    let empty_host = cli.run(&["work", "heaps"]).await;
    cli.run(&["work", "accept", "--default", "house"]).await;

    // Act
    let default_host = cli.run(&["work", "heaps"]).await;
    give_own(&server, &ada, "ada/personal", "ada-laptop").await?;
    let own = cli.run(&["work", "heaps"]).await;
    let default = cli.run(&["work", "heaps", "--default"]).await;
    let json = cli.run(&["work", "heaps", "--json"]).await;
    let default_json = cli.run(&["work", "heaps", "--default", "--json"]).await;

    // Assert
    expect_that!(
        empty.stdout,
        eq("Your default heaps have none yet. Add one with: upheap work accept --default <heap>\n")
    );
    expect_that!(
        empty_host.stdout,
        eq(
            "ada-laptop takes work from your default heaps; there are none yet. Add one with: upheap work accept <heap>\n"
        )
    );
    expect_that!(
        default_host.stdout,
        all![
            starts_with("ada-laptop takes work from your default heaps:\n"),
            contains_regex(r"(?m)^ada/house\s+House$")
        ]
    );
    expect_that!(
        own.stdout,
        all![
            starts_with("ada-laptop takes work from its own heaps:\n"),
            contains_regex(r"(?m)^ada/personal\s+Personal$"),
            not(contains_substring("House"))
        ]
    );
    expect_that!(
        default.stdout,
        all![
            starts_with("Your default heaps:\n"),
            contains_regex(r"(?m)^ada/house\s+House$")
        ]
    );
    let json: Value = serde_json::from_str(&json.stdout)?;
    expect_that!(json.as_object().map(|object| object.len()), some(eq(1)));
    expect_that!(json["heaps"][0]["slug"], eq(&json!("personal")));
    let default_json: Value = serde_json::from_str(&default_json.stdout)?;
    expect_that!(default_json["heaps"][0]["slug"], eq(&json!("house")));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn two_hosts_claim_from_their_own_working_sets() -> Result<()> {
    // Arrange: host A has Personal of its own, host B takes from the default heaps, which hold House. One item is
    // sent in each. B's host name has a domain, which the agent's name leaves out.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    add_house(&server, &ada).await?;
    let a = cli_in_heap(&server, &ada).await?;
    let b = host(&server, &ada, "bob-desktop.local").await?;
    give_own(&server, &ada, "ada/personal", "ada-laptop").await?;
    b.run(&["work", "accept", "--default", "house"]).await;
    let in_personal = server
        .add_item(&ada, HEAP, json!({ "title": "Rotate the certs" }))
        .await?;
    let in_house = server
        .add_item(&ada, HOUSE, json!({ "title": "Fix the gutter" }))
        .await?;
    let (in_personal, in_house) = (key(&in_personal)?.to_owned(), key(&in_house)?.to_owned());
    a.run(&["item", "send", &in_personal]).await;
    a.run(&["item", "send", "--heap", HOUSE, &in_house]).await;

    // Act
    let claimed_by_a = a.run(&["work", "claim", "--json"]).await;
    let claimed_by_b = b.run(&["work", "claim", "--json"]).await;

    // Assert
    let (by_a, by_b): (Value, Value) = (
        serde_json::from_str(&claimed_by_a.stdout)?,
        serde_json::from_str(&claimed_by_b.stdout)?,
    );
    expect_that!(by_a["run"]["item"]["key"], eq(&json!(in_personal)));
    expect_that!(by_b["run"]["item"]["key"], eq(&json!(in_house)));
    let mut names: Vec<String> = own_heaps(&server, &ada)
        .await?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.sort();
    expect_that!(names, elements_are![eq("ada-laptop"), eq("bob-desktop")]);
    Ok(())
}

#[gtest]
#[tokio::test]
async fn a_send_that_accepts_its_heap_adds_it_to_the_default_heaps_even_when_the_host_has_its_own() -> Result<()> {
    // Arrange: the host has House of its own, and Personal is in no set.
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    add_house(&server, &ada).await?;
    give_own(&server, &ada, "ada/house", "ada-laptop").await?;
    let cli = cli_in_heap(&server, &ada).await?;
    let item = server
        .add_item(&ada, HEAP, json!({ "title": "Rotate the certs" }))
        .await?;

    // Act
    let sent = cli.run(&["item", "send", key(&item)?, "--accept-heap"]).await;
    let default = cli.run(&["work", "heaps", "--default", "--quiet"]).await;
    let own = cli.run(&["work", "heaps", "--quiet"]).await;

    // Assert
    expect_that!(sent.exited(0), eq(true));
    expect_that!(default.stdout, eq("ada/personal\n"));
    expect_that!(own.stdout, eq("ada/house\n"));
    Ok(())
}

#[gtest]
#[tokio::test]
async fn without_a_host_name_a_loop_says_so_once_and_takes_work_from_the_default_heaps() -> Result<()> {
    // Arrange
    let server = TestServer::start().await?;
    let ada = server.register("ada", "Ada").await?;
    let mut cli = cli_in_heap(&server, &ada).await?;
    cli.env.hostname = None;

    // Act
    let looped = cli.run_work(ONCE, &idle_agent()).await;
    let heaps = cli.run(&["work", "heaps"]).await;

    // Assert
    expect_that!(looped.exited(0), eq(true));
    expect_that!(
        lines_with(&looped.stdout, "host name"),
        elements_are![eq(
            &"Can't read this machine's host name, so this loop takes work from your default heaps."
        )]
    );
    expect_that!(
        lines_with(&looped.stdout, "Added"),
        elements_are![eq(&"Added Personal to your default heaps.")]
    );
    expect_that!(
        heaps.stdout,
        all![
            starts_with("Your default heaps:\n"),
            contains_regex(r"(?m)^ada/personal\s+Personal$")
        ]
    );
    expect_that!(own_heaps(&server, &ada).await?, is_empty());
    Ok(())
}
