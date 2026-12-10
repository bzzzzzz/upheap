//! The work commands, for the agent's queue and its runs: their args and flows, and what they share.
//!
//! `next`, `queue` and `claim` look for work in some heaps for this host's agent, `log` lists what the agents reached,
//! and `heaps`, `accept` and `leave` keep the heaps this host takes work from; `reached`,
//! `hand-back`, `watch` and `finish` belong to a run, named by `UPHEAP_RUN`, which `claim` prints for a script to export, and
//! `run` is the loop that does all of it for an agent tool.

mod brief;
pub mod claim;
mod condense;
pub mod finish;
pub mod hand_back;
pub mod heaps;
mod kept;
pub mod log;
mod logs;
pub mod news;
pub mod next;
pub mod queue;
pub mod reached;
pub mod review_finish;
pub mod review_start;
pub mod run;
pub mod watch;
mod watches;
mod worktrees;

use api_types::common::{KindDto, StageDto};
use api_types::me::MeDto;
use api_types::turns::GoalDto;
use api_types::work::{AgentDto, AgentHeapDto, AgentsDto, RunEndDto, WorkItemDto};
use clap::Args;

use crate::client::{ApiClient, ClientError, Credential, NO_QUERY};
use crate::commands::UsageError;
use crate::lookup::{HeapHandle, HeapName, resolve_heap};

use self::heaps::{change_agent_heap, missing_agent_heaps};
use crate::{App, CliError};

/// The flag of the commands that look for work: repeatable.
#[derive(Args, Clone, Debug)]
pub struct HeapsArgs {
    /// A heap to look for work in: team/heap, or a heap slug only one of your teams has. Repeat for more: one
    /// queue, by each item's score times your priority for its heap (`upheap heap priority`), times 3 for an item an
    /// agent already had a run on in its current turn. Left out, UPHEAP_HEAP; without it, the heaps this host takes work
    /// from (`upheap work heaps`)
    #[arg(long = "heap", value_name = "HEAP")]
    pub names: Vec<String>,
}

/// A heap a command looks for work in: its handle as `team/heap`, and its name as the server gives it.
pub(super) struct NamedHeap {
    pub handle: String,
    pub path: HeapHandle,
    pub name: String,
}

/// The heaps a work command is given: `--heap`, or else `UPHEAP_HEAP`. None means the heaps this host takes work from.
fn given_heaps<'a>(args: &'a HeapsArgs, app: &'a App) -> Vec<&'a str> {
    if args.names.is_empty() {
        app.env.heap.as_deref().into_iter().collect()
    } else {
        args.names.iter().map(String::as_str).collect()
    }
}

/// The heaps a request to the work routes names, each once as `team/heap`, found among the caller's. Empty when none
/// is given: the server then takes the host's working set.
pub(super) async fn resolve_heaps(
    args: &HeapsArgs,
    app: &App,
    client: &ApiClient,
    token: &Credential,
) -> Result<Vec<String>, CliError> {
    let given = given_heaps(args, app);
    if given.is_empty() {
        return Ok(Vec::new());
    }
    let heaps = find_heaps(&given, client, token).await?;
    Ok(heaps.into_iter().map(|heap| heap.handle).collect())
}

/// [`resolve_heaps`], with each heap's name; when none is given, the default heap (`upheap heap use`) instead, which a
/// loop started with no heap adds to the heaps this host takes work from. Returns the heaps and whether they were given.
pub(super) async fn resolve_named_heaps(
    args: &HeapsArgs,
    app: &App,
    client: &ApiClient,
    token: &Credential,
) -> Result<(Vec<NamedHeap>, bool), CliError> {
    let given = given_heaps(args, app);
    if !given.is_empty() {
        return Ok((find_heaps(&given, client, token).await?, true));
    }
    let default: Vec<&str> = app.config.heap.as_deref().into_iter().collect();
    Ok((find_heaps(&default, client, token).await?, false))
}

/// This host's name as the agent's: the host name up to its first `.`, cleaned as the sign-in's device name is. `None`
/// when it can't be read or is blank. The domain part is dropped because it follows the network (`.local` at home,
/// `.lan` or a company domain elsewhere), and one machine should stay one agent.
pub(super) fn agent_name(app: &App) -> Option<String> {
    let hostname = app.env.hostname.as_deref()?;
    crate::auth::device_name(hostname.split('.').next().unwrap_or(hostname))
}

/// The agent named `name`, when it has at least one heap of its own: the heaps this host takes work from. Without
/// one, the host takes work from the default heaps.
pub(super) async fn own_agent(
    client: &ApiClient,
    token: &Credential,
    name: &str,
) -> Result<Option<AgentDto>, CliError> {
    let agents = client
        .get::<AgentsDto>(&["me", "agents"], NO_QUERY, token)
        .await
        .map_err(missing_agent_heaps)?;
    Ok(agents
        .value
        .agents
        .into_iter()
        .find(|agent| agent.name == name && !agent.heaps.is_empty()))
}

/// `heaps`, as the loop names them. Fails with [`SettingError::NoHeap`] when there are none.
///
/// [`SettingError::NoHeap`]: crate::config::SettingError::NoHeap
pub(super) fn named_heaps(heaps: Vec<AgentHeapDto>) -> Result<Vec<NamedHeap>, CliError> {
    if heaps.is_empty() {
        return Err(crate::config::SettingError::NoHeap.into());
    }
    Ok(heaps
        .into_iter()
        .map(|agent| agent.heap)
        .map(|heap| NamedHeap {
            handle: format!("{}/{}", heap.team_slug, heap.slug),
            path: HeapHandle {
                team: heap.team_slug,
                heap: heap.slug,
            },
            name: heap.name,
        })
        .collect())
}

/// The heaps `typed` names, each once, found among the caller's.
pub(super) async fn find_heaps(
    typed: &[&str],
    client: &ApiClient,
    token: &Credential,
) -> Result<Vec<NamedHeap>, CliError> {
    if typed.is_empty() {
        return Ok(Vec::new());
    }
    // Looked up among the caller's heaps, even when written in full, so a heap that isn't theirs is told apart from
    // an older server without the `/work` routes (which answers `404` for every one).
    let me = client.get::<MeDto>(&["me"], NO_QUERY, token).await?;
    let mut heaps: Vec<NamedHeap> = Vec::new();
    for &name in typed {
        let found = resolve_heap(HeapName::parse(name)?, &me.value)?;
        let handle = found.to_string();
        if heaps.iter().any(|heap| heap.handle == handle) {
            continue;
        }
        // `resolve_heap` found the heap among these, so its name is always there; the slug is a fallback only.
        let name = me
            .value
            .teams
            .iter()
            .filter(|team| team.slug == found.team)
            .flat_map(|team| &team.heaps)
            .find(|heap| heap.heap.slug == found.heap)
            .map_or_else(|| found.heap.clone(), |heap| heap.heap.name.clone());
        heaps.push(NamedHeap {
            handle,
            path: found,
            name,
        });
    }
    Ok(heaps)
}

/// Puts each of `heaps` among the heaps of `agent` (the default heaps when `None`), and returns the names of those it
/// added now, with the whole set after the last write; `None` when nothing was written. A server that doesn't know
/// agent heaps answers `404`: the heap is left out, as before they existed.
pub(super) async fn add_to_agent_heaps<'a>(
    heaps: &'a [NamedHeap],
    agent: Option<&str>,
    client: &ApiClient,
    token: &Credential,
) -> Result<(Vec<&'a str>, Option<Vec<AgentHeapDto>>), CliError> {
    let mut added = Vec::new();
    let mut set = None;
    for heap in heaps {
        match change_agent_heap(client, token, &heap.path, agent, true, false).await {
            Ok(done) => {
                if done.value.changed {
                    added.push(heap.name.as_str());
                }
                set = Some(done.value.heaps);
            }
            Err(ClientError::Problem { problem, .. }) if problem.status == 404 => {}
            Err(err) => return Err(err.into()),
        }
    }
    Ok((added, set))
}

/// The run `UPHEAP_RUN` names, for the commands that belong to one.
pub(super) fn current_run<'a>(app: &'a App, verb: &'static str) -> Result<&'a str, UsageError> {
    app.env.run.as_deref().ok_or(UsageError::NeedsRun { verb })
}

/// Fails for the commands that start and finish a review, which `UPHEAP_RUN` or `UPHEAP_REVIEW` would make the server
/// refuse: they are the loop's, after the run ended.
pub(super) fn in_run_refused(app: &App, verb: &'static str) -> Result<(), UsageError> {
    if app.env.run.is_some() || app.env.review.is_some() {
        return Err(UsageError::ReviewInRun { verb });
    }
    Ok(())
}

/// A `404` from a `/work` route means an older server without the `/work` routes (or, for a run's own routes,
/// doesn't know the run).
pub(super) fn missing_agents(err: ClientError, run: Option<&str>) -> CliError {
    match err {
        ClientError::Problem { ref problem, .. } if problem.status == 404 => match run {
            Some(run) => CliError::NoSuchRun { run: run.to_owned() },
            None => CliError::NoAgents,
        },
        other => other.into(),
    }
}

/// `note → with context`: where the item is going.
pub(super) fn journey(item: &WorkItemDto) -> String {
    format!("{} → {}", kind_word(item), goal_phrase(item.goal))
}

/// `journey` for an ended run: `note → defined (skipped with context)` when it reached past its turn's goal.
pub(super) fn ended_journey(item: &WorkItemDto, end: Option<RunEndDto>) -> String {
    match skipped_phrase(item).filter(|_| end == Some(RunEndDto::Reached)) {
        Some(phrase) => format!("{} → {phrase}", kind_word(item)),
        None => journey(item),
    }
}

fn kind_word(item: &WorkItemDto) -> &'static str {
    match item.kind {
        KindDto::Note => "note",
        KindDto::Task => "task",
        // No turn opens on a reminder, so the queue never holds one; this keeps the match total.
        KindDto::Reminder => "reminder",
        KindDto::Unknown => "item",
    }
}

/// `defined (skipped with context)` when the item went past the stage of its turn's goal, as a run that made a note a
/// defined task in a turn to with context: the stage it reached, then the goal it went past. `None` otherwise.
pub(super) fn skipped_phrase(item: &WorkItemDto) -> Option<String> {
    match (item.goal, item.stage) {
        (GoalDto::WithContext, StageDto::Defined) => Some(format!("defined (skipped {})", goal_phrase(item.goal))),
        _ => None,
    }
}

pub(super) const fn goal_phrase(goal: GoalDto) -> &'static str {
    match goal {
        GoalDto::WithContext => "with context",
        GoalDto::Defined => "defined",
        GoalDto::Done => "done",
        GoalDto::Unknown => "a state this version doesn't know",
    }
}

/// How a run ended in a word: `reached`, `asked`, `failed`, `taken back`, `handed back`, `hit the limit` or `watching`. `None` while it hasn't
/// ended, and for an end this version doesn't know.
pub(super) const fn end_word(end: Option<RunEndDto>) -> Option<&'static str> {
    match end {
        Some(RunEndDto::Reached) => Some("reached"),
        Some(RunEndDto::Asked) => Some("asked"),
        Some(RunEndDto::Failed) => Some("failed"),
        Some(RunEndDto::TakenBack) => Some("taken back"),
        Some(RunEndDto::HandedBack) => Some("handed back"),
        Some(RunEndDto::Limited) => Some("hit the limit"),
        Some(RunEndDto::Watching) => Some("watching"),
        Some(RunEndDto::Unknown) | None => None,
    }
}

/// `1 item waits for you` or `N items wait for you`, without an ending, or nothing at 0.
fn waiting_phrase(count: u32) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 item waits for you".to_owned()),
        n => Some(format!("{n} items wait for you")),
    }
}

/// `1 item waits for you.` or `N items wait for you.`, or nothing at 0.
pub(super) fn waiting_text(count: u32) -> Option<String> {
    waiting_phrase(count).map(|phrase| format!("{phrase}."))
}

/// `waiting_text(total)` with where they wait: `3 items wait for you: 2 in Work, 1 in House.`, each heap with its
/// count in the order given. Without heaps (a server that doesn't say), the plain total.
pub(super) fn waiting_by_heap_text(total: u32, by_heap: &[(&str, u32)]) -> Option<String> {
    let phrase = waiting_phrase(total)?;
    if by_heap.is_empty() {
        return Some(format!("{phrase}."));
    }
    let split: Vec<String> = by_heap
        .iter()
        .map(|(name, count)| format!("{count} in {name}"))
        .collect();
    Some(format!("{phrase}: {}.", split.join(", ")))
}

#[cfg(test)]
mod tests {
    use api_types::turns::ReachDto;
    use api_types::waiting::ItemHeapDto;
    use googletest::prelude::*;
    use uuid::Uuid;

    use super::*;

    #[gtest]
    fn one_heap_with_one_item_says_where_it_waits() {
        expect_that!(
            waiting_by_heap_text(1, &[("House", 1)]),
            some(eq("1 item waits for you: 1 in House."))
        );
    }

    #[gtest]
    fn several_heaps_are_listed_in_the_order_given() {
        expect_that!(
            waiting_by_heap_text(3, &[("Work", 2), ("House", 1)]),
            some(eq("3 items wait for you: 2 in Work, 1 in House."))
        );
    }

    #[gtest]
    fn without_heaps_it_is_the_plain_total() {
        expect_that!(waiting_by_heap_text(2, &[]), some(eq("2 items wait for you.")));
    }

    #[gtest]
    fn nothing_waiting_says_nothing() {
        expect_that!(waiting_by_heap_text(0, &[]), none());
    }

    fn item(kind: KindDto, stage: StageDto, goal: GoalDto) -> WorkItemDto {
        WorkItemDto {
            id: Uuid::nil(),
            key: "k3x9a".to_owned(),
            title: "Rotate the certs".to_owned(),
            kind,
            stage,
            heap: ItemHeapDto {
                id: Uuid::nil(),
                slug: "work".to_owned(),
                name: "Work".to_owned(),
                team_slug: "ada".to_owned(),
                team_name: "Ada".to_owned(),
            },
            goal,
            reach: ReachDto::One,
            line: None,
            runs: 1,
            started: true,
            failed_runs: 0,
        }
    }

    #[gtest]
    fn an_ended_run_that_went_past_with_context_says_it_skipped_it() {
        let skipped = item(KindDto::Task, StageDto::Defined, GoalDto::WithContext);
        expect_that!(
            ended_journey(&skipped, Some(RunEndDto::Reached)),
            eq("task → defined (skipped with context)")
        );
        expect_that!(
            ended_journey(&skipped, Some(RunEndDto::Asked)),
            eq("task → with context")
        );
        let plain = item(KindDto::Note, StageDto::WithContext, GoalDto::WithContext);
        expect_that!(
            ended_journey(&plain, Some(RunEndDto::Reached)),
            eq("note → with context")
        );
        let defined = item(KindDto::Task, StageDto::Defined, GoalDto::Defined);
        expect_that!(ended_journey(&defined, Some(RunEndDto::Reached)), eq("task → defined"));
    }
}
