//! The Jira commands: their args and flows.

pub mod link;
pub mod status;
pub mod sync;
pub mod unlink;

use api_types::me::MeDto;

use crate::client::{ApiClient, Credential, NO_QUERY};
use crate::commands::heap_api::is_not_found;
use crate::lookup::{HeapHandle, HeapName, resolve_heap};
use crate::{CliError, ClientError};

/// The heap `typed` names, which must be one of the caller's, so a `404` from the heap's Jira routes means the
/// server has no Jira sync.
async fn find_heap_of(typed: &str, client: &ApiClient, token: &Credential) -> Result<HeapHandle, CliError> {
    let me = client.get::<MeDto>(&["me"], NO_QUERY, token).await?;
    Ok(resolve_heap(HeapName::parse(typed)?, &me.value)?)
}

/// What a `404` from a heap's Jira route means: `jira_not_linked` says the heap has no epic, and any other `404` that
/// the server has no Jira sync (the heap is known to be the caller's, from `GET /me`), as `jira status` says. Other
/// errors pass.
fn jira_route_error(err: ClientError, heap: &HeapHandle) -> CliError {
    match &err {
        ClientError::Problem { problem, .. } if problem.code == "jira_not_linked" => {
            CliError::NotLinkedToJira { heap: heap.to_string() }
        }
        _ if is_not_found(&err) => CliError::NoJiraSync,
        _ => err.into(),
    }
}
