//! `upheap jira unlink <heap>`: stop mirroring a heap to its Jira epic.

use clap::Args;

use super::{find_heap_of, load_link, no_jira_on_not_found};
use crate::commands::SharedArgs;
use crate::commands::heap_api::HeapApi;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
#[command(
    about = "Stop mirroring a heap to its Jira epic",
    long_about = "Stop mirroring a heap to its Jira epic. The issues stay in Jira as they are, and linking the heap \
                  again, to any epic, reuses them."
)]
pub struct UnlinkArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Unlinks the heap and says so. `--json` and `--quiet` print nothing.
pub async fn run(args: UnlinkArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let handle = find_heap_of(&args.heap, &client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let link = load_link(&api).await?;
    client
        .delete_for_no_content(&api.path(&["jira"]), &token)
        .await
        .map_err(no_jira_on_not_found)?;
    if out.mode() == Mode::Human {
        out.line(&format!(
            "Unlinked {handle} from {}. The Jira issues stay as they are.",
            link.epic_key
        ))?;
    }
    Ok(())
}
