//! `upheap heap edit [<heap>]`: write or clear a heap's context, or put it under another heap.

use api_types::heaps::{HeapDto, HeapPatchDto};
use api_types::me::MeDto;
use clap::{ArgGroup, Args};

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::commands::heap_api::{HeapApi, ensure_same_team, named_heap, read_context, resolve_parent};
use crate::lookup::{HeapHandle, LookupError, find_heap, root_heap, team_heaps};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
#[command(group(ArgGroup::new("change").args(["context_file", "no_context"])))]
pub struct EditArgs {
    /// team/heap, or a heap slug only one of your teams has. Without it, the default heap
    #[arg(value_name = "HEAP")]
    pub heap: Option<String>,
    /// The heap's context, read from this file, or from stdin for `-`
    #[arg(long, value_name = "FILE")]
    pub context_file: Option<String>,
    /// Clear the heap's context
    #[arg(long)]
    pub no_context: bool,
    /// Put the heap under this heap of the same team: team/heap or its slug
    #[arg(long, value_name = "HEAP", conflicts_with = "no_parent")]
    pub parent: Option<String>,
    /// Gone, since every heap sits under its team's root heap: kept hidden to refuse it with the --parent that puts the
    /// heap under the root
    #[arg(long, hide = true)]
    pub no_parent: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Sets the context from the file as read (the server trims it, so an empty file clears it), or clears it, and puts the
/// heap under a heap of its team, all in one request. A parent of another team, a parent for the team's root heap and
/// `--no-parent` are refused before any write, with exit 3 like the server's refusals: `GET /me` comes first, so the
/// `--no-parent` hint can name the root. Human output says what changed; `--quiet` prints nothing and `--json` the
/// heap.
pub async fn run(args: EditArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    if args.context_file.is_none() && !args.no_context && args.parent.is_none() && !args.no_parent {
        if out.mode() == Mode::Human {
            out.line("Nothing to change: give --context-file, --no-context or --parent.")?;
        }
        return Ok(());
    }
    let name = named_heap(args.heap.as_deref(), app)?;
    let context = match &args.context_file {
        Some(path) => Some(Some(read_context(path, app).await?)),
        None => args.no_context.then_some(None),
    };
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let me = client.get::<MeDto>(&["me"], NO_QUERY, &token).await?;
    let (handle, overview) = find_heap(name, &me.value)?;
    let root = root_heap(team_heaps(&me.value, &handle.team));
    if args.no_parent {
        let root = root.map_or_else(
            || "the team's root heap".to_owned(),
            |root| {
                HeapHandle {
                    team: handle.team.clone(),
                    heap: root.heap.slug.clone(),
                }
                .to_string()
            },
        );
        return Err(LookupError::NoTopLevel {
            heap: handle.to_string(),
            root,
        }
        .into());
    }
    if args.parent.is_some() && root.is_some_and(|root| root.heap.id == overview.heap.id) {
        return Err(LookupError::RootHasNoParent {
            heap: handle.to_string(),
        }
        .into());
    }
    let parent = match &args.parent {
        Some(typed) => {
            let (parent, id) = resolve_parent(typed, &me.value)?;
            ensure_same_team(&parent, &handle.team)?;
            Some((parent, id))
        }
        None => None,
    };
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let current = api.get::<HeapDto>(&[], NO_QUERY).await?;
    let context_given = context.is_some();
    let patch = HeapPatchDto {
        context,
        parent_id: parent.as_ref().map(|(_, id)| Some(*id)),
        ..HeapPatchDto::default()
    };
    let edited = api.patch::<HeapDto>(&[], current.value.version, &patch).await?;
    match out.mode() {
        Mode::Json => out.json(&edited.body)?,
        Mode::Quiet => {}
        Mode::Human if edited.value.version == current.value.version => {
            out.line(&format!("No change to {handle}."))?;
        }
        Mode::Human => {
            if context_given && edited.value.context != current.value.context {
                out.line(&format!("Updated the context of {handle}."))?;
            }
            if let Some((parent, _)) = &parent
                && edited.value.parent_id != current.value.parent_id
            {
                out.line(&format!("Put {handle} under {parent}."))?;
            }
        }
    }
    Ok(())
}
