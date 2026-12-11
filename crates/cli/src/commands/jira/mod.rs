//! The Jira commands: their args and flows.

pub mod link;
pub mod status;
pub mod sync;
pub mod unlink;

use api_types::heaps::HeapDto;
use api_types::jira::JiraLinkDto;
use api_types::me::MeDto;

use crate::client::{ApiClient, Credential, NO_QUERY};
use crate::commands::heap_api::{HeapApi, is_not_found};
use crate::lookup::{HeapHandle, HeapName, resolve_heap};
use crate::{CliError, ClientError};

/// The heap `typed` names, which must be one of the caller's, so a `404` from the heap's Jira routes means the
/// server has no Jira sync.
async fn find_heap_of(typed: &str, client: &ApiClient, token: &Credential) -> Result<HeapHandle, CliError> {
    let me = client.get::<MeDto>(&["me"], NO_QUERY, token).await?;
    Ok(resolve_heap(HeapName::parse(typed)?, &me.value)?)
}

/// The link of the heap as the server shows it, or [`CliError::NotLinkedToJira`].
async fn load_link(api: &HeapApi<'_>) -> Result<JiraLinkDto, CliError> {
    let heap = api.get::<HeapDto>(&[], NO_QUERY).await?;
    heap.value.jira_link.ok_or_else(|| CliError::NotLinkedToJira {
        heap: api.heap.to_string(),
    })
}

/// `err`, or [`CliError::NoJiraSync`] when it is a `404`.
fn no_jira_on_not_found(err: ClientError) -> CliError {
    if is_not_found(&err) {
        CliError::NoJiraSync
    } else {
        err.into()
    }
}
