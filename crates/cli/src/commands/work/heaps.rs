//! `upheap work heaps`, `work accept <heap>` and `work leave <heap>`: the heaps this host takes work from.
//!
//! This host is an agent named by the host name. Its working set is its own heaps when it has any, else your default
//! heaps; `--default` acts on the default heaps instead. Both are kept with your account, so every machine sees the
//! same ones. The working set is where `work run`, `next`, `queue` and `claim` look for work when no `--heap` is
//! given.

use api_types::work::{AgentDto, AgentHeapChangeDto, AgentHeapDto, AgentHeapsDto};
use clap::Args;

use super::{NamedHeap, agent_name, find_heaps, own_agent};
use crate::client::{ApiClient, ClientError, Credential, Fetched, NO_QUERY};
use crate::commands::SharedArgs;
use crate::lookup::{HeapHandle, LookupError};
use crate::output::{Cell, Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct HeapsListArgs {
    /// Show your default heaps, not this host's heaps
    #[arg(long)]
    pub default: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

#[derive(Args, Debug)]
pub struct AcceptArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    /// Add to your default heaps, not this host's heaps
    #[arg(long)]
    pub default: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

#[derive(Args, Debug)]
pub struct LeaveArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    /// Take back the items your agent holds in the heap, and go on. Without it, a heap where it holds items is not
    /// left: the command lists them and exits 3
    #[arg(long)]
    pub take_back: bool,
    /// Take out of your default heaps, not this host's heaps
    #[arg(long)]
    pub default: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Puts the heap `handle` (`team/heap`) in the heaps of `agent` (your default heaps when `None`), or takes it out, and
/// answers with the whole set.
pub(super) async fn change_agent_heap(
    client: &ApiClient,
    token: &Credential,
    heap: &HeapHandle,
    agent: Option<&str>,
    add: bool,
    take_back: bool,
) -> Result<Fetched<AgentHeapChangeDto>, ClientError> {
    let path = ["teams", heap.team.as_str(), "heaps", heap.heap.as_str(), "agent"];
    let mut query = Vec::new();
    if take_back {
        query.push(("take_back", "true"));
    }
    query.extend(agent.map(|name| ("agent", name)));
    if add {
        client.put_with_query(&path, &query, &(), token).await
    } else {
        client.delete_with_query(&path, &query, token).await
    }
}

/// The agent whose heaps a command acts on: this host's, when it has heaps of its own and `default` isn't asked for.
/// `None` means your default heaps.
async fn host_agent(
    default: bool,
    app: &App,
    client: &ApiClient,
    token: &Credential,
) -> Result<Option<AgentDto>, CliError> {
    match agent_name(app) {
        Some(name) if !default => own_agent(client, token, &name).await,
        _ => Ok(None),
    }
}

/// Your default heaps, as the server gives them.
pub(super) async fn read_agent_heaps(
    client: &ApiClient,
    token: &Credential,
) -> Result<Fetched<AgentHeapsDto>, CliError> {
    client
        .get::<AgentHeapsDto>(&["me", "agent-heaps"], NO_QUERY, token)
        .await
        .map_err(missing_agent_heaps)
}

/// Lists the heaps this host takes work from, by team and heap, as `team/heap` and the heap's name: its own heaps when
/// it has some, else your default heaps (`--default` for those). An empty set says how to add one. `--quiet` prints one
/// `team/heap` per line; `--json` the server's answer. Exit 0 either way.
pub async fn list(args: HeapsListArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let own = host_agent(args.default, app, &client, &token).await?;
    // The host's own heaps when it has some, else the default heaps, in the shape `/me/agent-heaps` answers.
    let (heaps, body, own_host) = match own {
        Some(agent) => {
            let set = AgentHeapsDto { heaps: agent.heaps };
            let body = serde_json::to_string(&set).map_err(std::io::Error::other)?;
            (set.heaps, body, Some(agent.name))
        }
        None => {
            let set = read_agent_heaps(&client, &token).await?;
            (set.value.heaps, set.body, None)
        }
    };
    match out.mode() {
        Mode::Json => out.json(&body)?,
        Mode::Quiet => {
            for agent in &heaps {
                out.line(&format!("{}/{}", agent.heap.team_slug, agent.heap.slug))?;
            }
        }
        Mode::Human => {
            let host = agent_name(app).filter(|_| !args.default);
            let (title, empty) = match (own_host, host) {
                (Some(host), _) => (format!("{host} takes work from its own heaps:"), String::new()),
                (None, Some(host)) => (
                    format!("{host} takes work from your default heaps:"),
                    format!(
                        "{host} takes work from your default heaps; there are none yet. Add one with: upheap work accept <heap>"
                    ),
                ),
                (None, None) => (
                    "Your default heaps:".to_owned(),
                    "Your default heaps have none yet. Add one with: upheap work accept --default <heap>".to_owned(),
                ),
            };
            if heaps.is_empty() {
                out.line(&empty)?;
            } else {
                out.line(&title)?;
                for line in out.render_table(&heap_rows(&heaps)) {
                    out.table_line("", &line)?;
                }
            }
        }
    }
    Ok(())
}

fn heap_rows(heaps: &[AgentHeapDto]) -> Vec<Vec<Cell>> {
    let mut rows = vec![vec![Cell::toned("HEAP", Tone::Dim), Cell::toned("NAME", Tone::Dim)]];
    rows.extend(heaps.iter().map(|agent| {
        let heap = &agent.heap;
        vec![
            Cell::toned(format!("{}/{}", heap.team_slug, heap.slug), Tone::Strong),
            Cell::new(heap.name.clone()),
        ]
    }));
    rows
}

/// Adds a heap to the heaps this host takes work from (`--default`: your default heaps) and says so, or says it
/// already was one. `--quiet` prints the heap as `team/heap`; `--json` the server's answer. Exit 0 either way. Refused
/// inside a run.
pub async fn accept(args: AcceptArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    change(&args.heap, args.default, &args.shared, Change::Add, app, out).await
}

/// Takes a heap out of the heaps this host takes work from (`--default`: your default heaps) and says so, or says it
/// wasn't one. Output as for `accept`.
pub async fn leave(args: LeaveArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    change(
        &args.heap,
        args.default,
        &args.shared,
        Change::Leave {
            take_back: args.take_back,
        },
        app,
        out,
    )
    .await
}

#[derive(Clone, Copy)]
enum Change {
    Add,
    Leave { take_back: bool },
}

async fn change(
    typed: &str,
    default: bool,
    shared: &SharedArgs,
    kind: Change,
    app: &App,
    out: &mut Output,
) -> Result<(), CliError> {
    let (add, take_back) = match kind {
        Change::Add => (true, false),
        Change::Leave { take_back } => (false, take_back),
    };
    let client = app.client(app.server(shared)?)?;
    let token = app.access_token(&client).await?;
    let heaps = find_heaps(&[typed], &client, &token).await?;
    let NamedHeap { handle, path, name } = heaps
        .into_iter()
        .next()
        .ok_or_else(|| LookupError::UnknownHeap { name: typed.to_owned() })?;
    // The host's own heaps when it has some, else the default heaps.
    let host = host_agent(default, app, &client, &token).await?.map(|agent| agent.name);
    // The heap was found among the caller's, so a `404` here is a server without agent heaps.
    let done = change_agent_heap(&client, &token, &path, host.as_deref(), add, take_back)
        .await
        .map_err(missing_agent_heaps)?;
    // Held items and nothing changed: the preview. Nothing was written, so the command didn't do what was asked.
    let held = !done.value.taken_back.is_empty() || !done.value.finishing.is_empty();
    if !add && !done.value.changed && held {
        match out.mode() {
            Mode::Json => out.json(&done.body)?,
            Mode::Quiet => {}
            Mode::Human => {
                for line in preview_lines(&done.value, &name, &handle) {
                    out.line(&line)?;
                }
            }
        }
        return Err(CliError::Reported { exit_code: 3 });
    }
    match out.mode() {
        Mode::Json => out.json(&done.body)?,
        Mode::Quiet => out.line(&handle)?,
        Mode::Human => {
            let mut text = match (&host, add, done.value.changed) {
                (Some(host), true, true) => format!("{host} now takes work from {name} ({handle})."),
                (Some(host), true, false) => format!("{host} already takes work from {name} ({handle})."),
                (Some(host), false, true) => format!("{host} no longer takes work from {name} ({handle})."),
                (Some(host), false, false) => format!("{host} didn't take work from {name} ({handle})."),
                (None, true, true) => format!("Your default heaps now include {name} ({handle})."),
                (None, true, false) => format!("Your default heaps already include {name} ({handle})."),
                (None, false, true) => format!("Your default heaps no longer include {name} ({handle})."),
                (None, false, false) => format!("Your default heaps didn't include {name} ({handle})."),
            };
            if host.is_some() && !add && done.value.heaps.is_empty() {
                text.push_str(" It takes work from your default heaps again.");
            }
            if held {
                let (back, finishing) = (done.value.taken_back.len(), done.value.finishing.len());
                text = format!(
                    "{text} Took back {back} {}; {finishing} {} first.",
                    if back == 1 { "item" } else { "items" },
                    if finishing == 1 { "run finishes" } else { "runs finish" },
                );
            }
            out.line(&text)?;
        }
    }
    Ok(())
}

/// What taking the heap out would do, as the lines `work leave` prints before it stops.
fn preview_lines(change: &AgentHeapChangeDto, name: &str, handle: &str) -> Vec<String> {
    let total = change.taken_back.len() + change.finishing.len();
    let mut lines = vec![format!(
        "Your agent holds {total} {} in {name} ({handle}):",
        if total == 1 { "item" } else { "items" }
    )];
    for (label, items) in [
        ("taken back now:", &change.taken_back),
        ("finishes its run first:", &change.finishing),
    ] {
        for (index, held) in items.iter().enumerate() {
            let label = if index == 0 { label } else { "" };
            lines.push(format!("  {label:<24}{}  {}", held.key, held.title));
        }
    }
    lines.push("Nothing changed. Run again with --take-back to go on.".to_owned());
    lines
}

/// A `404` from an agent heaps route: a server older than agent heaps.
pub(super) fn missing_agent_heaps(err: ClientError) -> CliError {
    match err {
        ClientError::Problem { ref problem, .. } if problem.status == 404 => CliError::NoAgentHeaps,
        other => other.into(),
    }
}
