//! `upheap work heaps`, `work accept <heap>` and `work leave <heap>`: the heaps your agent takes work from.
//!
//! The set is kept with your account, so every machine sees the same one. It is where `work run`, `next`, `queue` and
//! `claim` look for work when no `--heap` is given.

use api_types::work::{AgentHeapChangeDto, AgentHeapsDto};
use clap::Args;

use super::{HeapsArgs, NamedHeap, resolve_named_heaps};
use crate::client::{ApiClient, ClientError, Credential, Fetched, NO_QUERY};
use crate::commands::SharedArgs;
use crate::lookup::{HeapHandle, LookupError};
use crate::output::{Cell, Mode, Output, Tone};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct HeapsListArgs {
    #[command(flatten)]
    pub shared: SharedArgs,
}

#[derive(Args, Debug)]
pub struct AcceptArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    #[command(flatten)]
    pub shared: SharedArgs,
}

#[derive(Args, Debug)]
pub struct LeaveArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Puts the heap `handle` (`team/heap`) in your agent's heaps, or takes it out, and answers with the whole set.
pub(super) async fn change_agent_heap(
    client: &ApiClient,
    token: &Credential,
    heap: &HeapHandle,
    add: bool,
) -> Result<Fetched<AgentHeapChangeDto>, ClientError> {
    let path = ["teams", heap.team.as_str(), "heaps", heap.heap.as_str(), "agent"];
    if add {
        client.put(&path, &(), token).await
    } else {
        client.delete(&path, token).await
    }
}

/// The heaps your agent takes work from, as the server gives them.
pub(super) async fn read_agent_heaps(
    client: &ApiClient,
    token: &Credential,
) -> Result<Fetched<AgentHeapsDto>, CliError> {
    client
        .get::<AgentHeapsDto>(&["me", "agent-heaps"], NO_QUERY, token)
        .await
        .map_err(missing_agent_heaps)
}

/// Lists the heaps your agent takes work from, by team and heap, as `team/heap` and the heap's name. An empty set
/// says how to add one. `--quiet` prints one `team/heap` per line; `--json` the server's answer. Exit 0 either way.
pub async fn list(args: HeapsListArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let set = read_agent_heaps(&client, &token).await?;
    match out.mode() {
        Mode::Json => out.json(&set.body)?,
        Mode::Quiet => {
            for heap in &set.value.heaps {
                out.line(&format!("{}/{}", heap.team_slug, heap.slug))?;
            }
        }
        Mode::Human if set.value.heaps.is_empty() => {
            out.line("Your agent takes work from no heaps yet. Add one with: upheap work accept <heap>")?;
        }
        Mode::Human => {
            let mut rows = vec![vec![Cell::toned("HEAP", Tone::Dim), Cell::toned("NAME", Tone::Dim)]];
            rows.extend(set.value.heaps.iter().map(|heap| {
                vec![
                    Cell::toned(format!("{}/{}", heap.team_slug, heap.slug), Tone::Strong),
                    Cell::new(heap.name.clone()),
                ]
            }));
            for line in out.render_table(&rows) {
                out.table_line("", &line)?;
            }
        }
    }
    Ok(())
}

/// Adds a heap to your agent's heaps and says so, or says it already was one. `--quiet` prints the heap as
/// `team/heap`; `--json` the server's answer. Exit 0 either way. Refused inside a run.
pub async fn accept(args: AcceptArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    change(&args.heap, &args.shared, true, app, out).await
}

/// Takes a heap out of your agent's heaps and says so, or says it wasn't one. Output as for `accept`.
pub async fn leave(args: LeaveArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    change(&args.heap, &args.shared, false, app, out).await
}

async fn change(typed: &str, shared: &SharedArgs, add: bool, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(shared)?)?;
    let token = app.access_token(&client).await?;
    let named = HeapsArgs {
        names: vec![typed.to_owned()],
    };
    let heaps = resolve_named_heaps(&named, app, &client, &token).await?;
    let NamedHeap { handle, path, name } = heaps
        .into_iter()
        .next()
        .ok_or_else(|| LookupError::UnknownHeap { name: typed.to_owned() })?;
    // The heap was found among the caller's, so a `404` here is a server without agent heaps.
    let done = change_agent_heap(&client, &token, &path, add)
        .await
        .map_err(missing_agent_heaps)?;
    match out.mode() {
        Mode::Json => out.json(&done.body)?,
        Mode::Quiet => out.line(&handle)?,
        Mode::Human => {
            let text = match (add, done.value.changed) {
                (true, true) => format!("Your agent now takes work from {name} ({handle})."),
                (true, false) => format!("Your agent already takes work from {name} ({handle})."),
                (false, true) => format!("Your agent no longer takes work from {name} ({handle})."),
                (false, false) => format!("Your agent didn't take work from {name} ({handle})."),
            };
            out.line(&text)?;
        }
    }
    Ok(())
}

/// A `404` from an agent heaps route: a server older than agent heaps.
fn missing_agent_heaps(err: ClientError) -> CliError {
    match err {
        ClientError::Problem { ref problem, .. } if problem.status == 404 => CliError::NoAgentHeaps,
        other => other.into(),
    }
}
