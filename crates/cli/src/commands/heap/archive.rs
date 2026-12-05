//! `upheap heap archive [<heap>]` and `upheap heap unarchive [<heap>]`: make a heap read-only, or writable again,
//! with the heaps under it that went or come back with it.

use api_types::heaps::HeapDto;
use api_types::me::MeDto;
use clap::Args;
use uuid::Uuid;

use crate::client::{ClientError, NO_QUERY};
use crate::commands::SharedArgs;
use crate::commands::heap_api::{HeapApi, named_heap};
use crate::error::shell_quoted;
use crate::lookup::{HeapHandle, LookupError, find_heap, root_heap, team_heaps};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
pub struct ArchiveArgs {
    /// team/heap, or a heap slug only one of your teams has. Without it, the default heap
    #[arg(value_name = "HEAP")]
    pub heap: Option<String>,
    /// Archive the heaps under it too, at every depth. Without it, a heap with active heaps under it is refused,
    /// naming them
    #[arg(long)]
    pub with_descendants: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

#[derive(Args, Debug)]
pub struct UnarchiveArgs {
    /// team/heap, or a heap slug only one of your teams has. Without it, the default heap
    #[arg(value_name = "HEAP")]
    pub heap: Option<String>,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Archives the heap, and the heaps under it when `--with-descendants` says so. One with active heaps under it is
/// refused without the flag, naming them and the command that goes ahead. The team's root heap is refused before the
/// request. Archiving one that is archived already
/// succeeds and says so. Which heaps went with it is found by comparing `GET /me` before and after, since the response
/// carries only the heap. Human output says what was done; `--quiet` prints nothing and `--json` the heap.
pub async fn run(args: ArchiveArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = named_heap(args.heap.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let before = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let (handle, overview) = find_heap(name, &before.value)?;
    if root_heap(team_heaps(&before.value, &handle.team)).is_some_and(|root| root.heap.id == overview.heap.id) {
        return Err(LookupError::RootNotArchived {
            heap: handle.to_string(),
        }
        .into());
    }
    let was_archived = overview.heap.archived;
    let overview_id = overview.heap.id;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let query: Vec<(&str, &str)> = args
        .with_descendants
        .then_some(("with_descendants", "true"))
        .into_iter()
        .collect();
    let archived = client
        .post_with_query::<HeapDto>(&api.path(&["archive"]), &query, &serde_json::json!({}), &token)
        .await
        .map_err(|err| refused(err, &handle))?;
    match out.mode() {
        Mode::Json => out.json(&archived.body)?,
        Mode::Quiet => {}
        Mode::Human if was_archived => out.line(&format!("{handle} was archived already."))?,
        Mode::Human => {
            // The heap is archived by now, so a failed read only loses the list of heaps that went with it.
            let others = match client.get::<MeDto>(&["me"], NO_QUERY, &token).await {
                Ok(after) => changed_heaps(&before.value, &after.value, overview_id, &handle, true),
                Err(_) => Vec::new(),
            };
            out.line(&done_line("Archived", &handle, &others))?;
        }
    }
    Ok(())
}

/// Makes the heap writable again, with the heaps under it that archiving it took along. Unarchiving one that is
/// active succeeds and says so. Human output says what was done; `--quiet` prints nothing and `--json` the heap.
pub async fn run_unarchive(args: UnarchiveArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let name = named_heap(args.heap.as_deref(), app)?;
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let before = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let (handle, overview) = find_heap(name, &before.value)?;
    let was_archived = overview.heap.archived;
    let overview_id = overview.heap.id;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let unarchived = api.post::<HeapDto>(&["unarchive"], &serde_json::json!({})).await?;
    match out.mode() {
        Mode::Json => out.json(&unarchived.body)?,
        Mode::Quiet => {}
        Mode::Human if !was_archived => out.line(&format!("{handle} wasn't archived."))?,
        Mode::Human => {
            // The heap is unarchived by now, so a failed read only loses the list of heaps that went with it.
            let others = match client.get::<MeDto>(&["me"], NO_QUERY, &token).await {
                Ok(after) => changed_heaps(&before.value, &after.value, overview_id, &handle, false),
                Err(_) => Vec::new(),
            };
            out.line(&done_line("Unarchived", &handle, &others))?;
        }
    }
    Ok(())
}

/// The handles of the heaps under the heap `id`, at any depth in `after`'s tree, that were not `archived` in `before`
/// and are in `after`, in `after`'s order. Only heaps under it, so another admin's change elsewhere in the team isn't
/// reported as this one's.
fn changed_heaps(before: &MeDto, after: &MeDto, id: Uuid, heap: &HeapHandle, archived: bool) -> Vec<HeapHandle> {
    let Some(team) = after.teams.iter().find(|team| team.slug == heap.team) else {
        return Vec::new();
    };
    let was: Vec<Uuid> = before
        .teams
        .iter()
        .filter(|team| team.slug == heap.team)
        .flat_map(|team| &team.heaps)
        .filter(|was| was.heap.archived != archived)
        .map(|was| was.heap.id)
        .collect();
    let mut under = vec![id];
    while let Some(child) = team
        .heaps
        .iter()
        .find(|h| !under.contains(&h.heap.id) && h.parent_id.is_some_and(|parent| under.contains(&parent)))
    {
        under.push(child.heap.id);
    }
    team.heaps
        .iter()
        .filter(|now| {
            now.heap.archived == archived
                && now.heap.id != id
                && was.contains(&now.heap.id)
                && under.contains(&now.heap.id)
        })
        .map(|now| HeapHandle {
            team: heap.team.clone(),
            heap: now.heap.slug.clone(),
        })
        .collect()
}

/// `Archived infra/backlog.`, or `Archived infra/backlog, with infra/ops and infra/kernel.`
fn done_line(verb: &str, heap: &HeapHandle, others: &[HeapHandle]) -> String {
    if others.is_empty() {
        return format!("{verb} {heap}.");
    }
    let handles: Vec<String> = others.iter().map(HeapHandle::to_string).collect();
    format!("{verb} {heap}, with {}.", joined(&handles))
}

/// `a`, `a and b`, or `a, b and c`.
fn joined(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

/// The refusal `err` of an archive as the error to report: for `heap_has_descendants`, the heaps it would archive
/// and the command that goes ahead. Any other refusal stays as the server gave it.
fn refused(err: ClientError, heap: &HeapHandle) -> CliError {
    let descendants = match &err {
        ClientError::Problem { problem, .. } if problem.code == "heap_has_descendants" => {
            problem.descendants.as_ref().filter(|heaps| !heaps.is_empty())
        }
        _ => None,
    };
    let Some(descendants) = descendants else {
        return CliError::Client(err);
    };
    let handles: Vec<String> = descendants
        .iter()
        .map(|under| format!("{}/{}", heap.team, under.slug))
        .collect();
    let width = handles.iter().map(|handle| handle.chars().count()).max().unwrap_or(0);
    let mut lines = vec![format!(
        "error: archiving {heap} archives these heaps under it too (heap_has_descendants):"
    )];
    for (handle, under) in handles.iter().zip(descendants) {
        lines.push(format!("  {handle:<width$}  {}", under.name));
    }
    lines.push(format!("Unarchiving {heap} brings them back. To go ahead, run:"));
    lines.push(format!(
        "  upheap heap archive {} --with-descendants",
        shell_quoted(&heap.to_string())
    ));
    CliError::WriteRefused { lines, source: err }
}
