//! `upheap jira link <heap> <epic-key>`: mirror a heap's items to child issues of a Jira epic.

use api_types::common::NeedDto;
use api_types::heaps::HeapDto;
use api_types::jira::LinkJiraEpicRequestDto;
use clap::Args;

use super::{find_heap_of, jira_route_error};
use crate::commands::heap_api::HeapApi;
use crate::commands::{SharedArgs, parse_api_value};
use crate::output::{Mode, Output};
use crate::{App, CliError};

#[derive(Args, Debug)]
#[command(
    about = "Mirror a heap to a Jira epic",
    long_about = "Mirror a heap to a Jira epic: from the next tick on, each open item of the heap is a child issue of \
                  the epic, with its title, context and state kept current. Only the person the server's Jira account \
                  belongs to may, and only on a heap they are an admin of."
)]
pub struct LinkArgs {
    /// team/heap, or a heap slug only one of your teams has
    #[arg(value_name = "HEAP")]
    pub heap: String,
    /// The epic's key, such as PROJ-12
    #[arg(value_name = "EPIC-KEY")]
    pub epic_key: String,
    /// The name of the issue type new child issues get (Task by default)
    #[arg(long, value_name = "NAME")]
    pub issue_type: Option<String>,
    /// The Jira priority name for each need, replacing its default: NEED=NAME, separated by commas, such as
    /// idea=Lowest,critical=High. The needs are idea, nice_to_have, expected and critical, which default to Lowest,
    /// Low, Medium and Highest. Linking again without it goes back to the defaults
    #[arg(long, value_name = "NEED=NAME,...", value_delimiter = ',', value_parser = parse_priority)]
    pub priority_map: Vec<(NeedDto, String)>,
    #[command(flatten)]
    pub shared: SharedArgs,
}

/// Reads `NEED=NAME`, split at the first `=`. The need is one of the API's; Jira says if it doesn't know the name.
fn parse_priority(raw: &str) -> Result<(NeedDto, String), String> {
    let bad = || {
        format!(
            "--priority-map takes NEED=NAME pairs, such as idea=Lowest,critical=High, with a need of idea, \
             nice_to_have, expected or critical; got `{raw}`"
        )
    };
    let (need, name) = raw.split_once('=').ok_or_else(bad)?;
    let need = parse_api_value::<NeedDto>(need.trim()).map_err(|_| bad())?;
    Ok((need, name.trim().to_owned()))
}

/// Links the heap and says so. `--json` prints the heap as the server returns it, and `--quiet` nothing.
pub async fn run(args: LinkArgs, app: &App, out: &mut Output) -> Result<(), CliError> {
    let client = app.client(app.server(&args.shared)?)?;
    let token = app.access_token(&client).await?;
    let handle = find_heap_of(&args.heap, &client, &token).await?;
    let api = HeapApi {
        client: &client,
        token: &token,
        heap: &handle,
    };
    let body = LinkJiraEpicRequestDto {
        epic_key: args.epic_key,
        issue_type: args.issue_type,
        priority_map: (!args.priority_map.is_empty()).then(|| args.priority_map.into_iter().collect()),
    };
    let saved = api
        .put_declared::<HeapDto>(&["jira"], &body)
        .await
        .map_err(|err| match err {
            CliError::Client(err) => jira_route_error(err, &handle),
            other => other,
        })?;
    match out.mode() {
        Mode::Json => out.json(&saved.body)?,
        Mode::Quiet => {}
        Mode::Human => {
            let link = saved.value.jira_link.as_ref();
            out.line(&format!(
                "Linked {handle} to {} ({}). The next tick creates its issues; `upheap jira sync {handle}` does it now.",
                link.map_or("", |link| link.epic_key.as_str()),
                link.map_or("", |link| link.url.as_str()),
            ))?;
        }
    }
    Ok(())
}
