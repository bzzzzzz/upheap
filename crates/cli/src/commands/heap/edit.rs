//! `upheap heap edit [<heap>]`: write or clear a heap's context, or put it under another heap or at the top level.

use api_types::heaps::{HeapDto, HeapPatchDto};
use api_types::me::MeDto;
use clap::{ArgGroup, Args};

use crate::client::NO_QUERY;
use crate::commands::SharedArgs;
use crate::commands::heap_api::{HeapApi, ensure_same_team, named_heap, read_context, resolve_parent};
use crate::lookup::resolve_heap;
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
    /// Make the heap a top-level heap
    #[arg(long)]
    pub no_parent: bool,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Sets the context from the file as read (the server trims it, so an empty file clears it), or clears it, and puts the
/// heap under a heap of its team or at the top level, all in one request. A parent of another team is refused before
/// any write. Human output says what changed; `--quiet` prints nothing and `--json` the heap.
pub async fn run(args: EditArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    if args.context_file.is_none() && !args.no_context && args.parent.is_none() && !args.no_parent {
        if out.mode() == Mode::Human {
            out.line("Nothing to change: give --context-file, --no-context, --parent or --no-parent.")?;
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
    let handle = resolve_heap(name, &me.value)?;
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
        parent_id: match &parent {
            Some((_, id)) => Some(Some(*id)),
            None => args.no_parent.then_some(None),
        },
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
            if edited.value.parent_id != current.value.parent_id {
                match &parent {
                    Some((parent, _)) => out.line(&format!("Put {handle} under {parent}."))?,
                    None => out.line(&format!("Moved {handle} to the top level."))?,
                }
            }
        }
    }
    Ok(())
}
