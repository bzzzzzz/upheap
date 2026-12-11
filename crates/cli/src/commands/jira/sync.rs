//! `upheap jira sync <heap>`: push what changed to Jira now.

use api_types::jira::JiraSyncDto;
use clap::Args;

use super::{find_heap_of, load_link, no_jira_on_not_found};
use crate::commands::SharedArgs;
use crate::commands::heap_api::HeapApi;
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
#[command(
    about = "Push what changed to Jira now",
    long_about = "Push what changed to Jira now, instead of at the next tick. It pushes every linked heap's items, not \
                  only this heap's."
)]
pub struct SyncArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Runs the sync and says what it did. `--json` prints the server's body and `--quiet` nothing.
pub async fn run(args: SyncArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let handle = find_heap_of(&args.heap, &client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    load_link(&api).await?;
    let done = api
        .post::<JiraSyncDto>(&["jira", "sync"], &serde_json::json!({}))
        .await
        .map_err(|err| match err {
            CliError::Client(err) => no_jira_on_not_found(err),
            other => other,
        })?;
    match out.mode() {
        Mode::Json => out.json(&done.body)?,
        Mode::Quiet => {}
        Mode::Human => out.line(&format!(
            "Pushed {} items, {} failed, {} left for the next tick.",
            done.value.pushed, done.value.failed, done.value.left
        ))?,
    }
    Ok(())
}
