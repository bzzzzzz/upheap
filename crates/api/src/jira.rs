//! The Jira account the server is set up with.

use api_types::heaps::HeapDto;
use api_types::jira::{JiraAccountDto, JiraCheckDto, JiraDto, JiraLinkDto, JiraSyncDto, LinkJiraEpicRequestDto};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use service::jira::{HeapJiraLink, JiraView, PushSummary};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::extract::{ApiJson, ClientTimeZone, CurrentUser, TimeZoneHeader};
use crate::heaps::to_heap_dto;
use crate::paths::{HeapParams, HeapPath};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_jira))
        .routes(routes!(link_heap, unlink_heap))
        .routes(routes!(sync_heap))
}

/// The Jira site the server is set up with and how its account was last checked.
#[utoipa::path(get, path = "/jira", tag = "jira", security(("session" = [])),
    responses((status = 200, body = JiraDto), (status = 401, description = "`unauthenticated`", body = Problem),
        (status = 404, description = "`not_found`: the server has no Jira sync", body = Problem)))]
async fn get_jira(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
) -> Result<Json<JiraDto>, ApiError> {
    let view = state.services.load_jira(principal).await?;
    Ok(Json(to_dto(view)))
}

fn to_dto(view: JiraView) -> JiraDto {
    JiraDto {
        site: view.site,
        check: view.check.map(|check| JiraCheckDto {
            status: check.status.into(),
            at: check.at.as_millis(),
            account: check.account.map(|account| JiraAccountDto {
                account_id: account.account_id,
                display_name: account.display_name,
            }),
            message: check.message,
        }),
    }
}

pub(crate) fn to_jira_link_dto(link: HeapJiraLink) -> JiraLinkDto {
    JiraLinkDto {
        epic_key: link.epic_key,
        url: link.url,
        last_pass_at: link.last_pass_at.map(domain::Timestamp::as_millis),
        last_error: link.last_error,
    }
}

/// Links the heap to a Jira epic, or moves its link to another epic, and answers with the heap. The epic must exist
/// for the server's Jira account and be an epic. From then on every item of the heap that isn't closed becomes a
/// child issue of the epic, with its title, context and state, on the next tick. Only the person the server's Jira
/// account belongs to, and only on a heap they are an admin of; everyone else gets `403`. The issues of a heap linked
/// before are reused, not made again. Dates written to Jira (the due date, a loose due in the description) use the
/// request's time zone, UTC when it has none.
#[utoipa::path(put, path = "/teams/{team}/heaps/{heap}/jira", tag = "jira", security(("session" = [])),
    params(HeapParams, TimeZoneHeader), request_body = LinkJiraEpicRequestDto,
    responses(
        (status = 200, body = HeapDto),
        (status = 403, body = Problem),
        (status = 404, description = "`not_found`: no such heap, or the server has no Jira sync", body = Problem),
        (status = 422, description = "`jira_epic_not_found`, `jira_not_an_epic`, or invalid fields (`issue_type` is empty or over 255 characters)", body = Problem),
        (status = 502, description = "`jira_unavailable`: Jira can't be reached or refused the account", body = Problem),
    ))]
async fn link_heap(
    State(state): State<AppState>,
    path: HeapPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<LinkJiraEpicRequestDto>,
) -> Result<Json<HeapDto>, ApiError> {
    let priority_map = body
        .priority_map
        .into_iter()
        .flatten()
        .map(|(need, name)| (need.into(), name))
        .collect();
    let view = state
        .services
        .link_heap_to_jira_epic(
            path.principal,
            path.heap.heap_id,
            &body.epic_key,
            body.issue_type.as_deref(),
            priority_map,
            &tz,
        )
        .await?;
    Ok(Json(to_heap_dto(view)))
}

/// Unlinks the heap from its Jira epic. The issues stay in Jira as they are, and linking the heap again to any epic
/// reuses them. Allowed to the same person as `PUT`.
#[utoipa::path(delete, path = "/teams/{team}/heaps/{heap}/jira", tag = "jira", security(("session" = [])),
    params(HeapParams),
    responses(
        (status = 204),
        (status = 403, body = Problem),
        (status = 404, description = "`not_found`: no such heap, or the server has no Jira sync; `jira_not_linked`: the heap has no link", body = Problem),
    ))]
async fn unlink_heap(State(state): State<AppState>, path: HeapPath) -> Result<StatusCode, ApiError> {
    state
        .services
        .unlink_heap_from_jira_epic(path.principal, path.heap.heap_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Pushes what changed to Jira now, instead of at the next tick: runs the Jira job, which pushes every linked heap's
/// items, not only this one's. Allowed to the same person as `PUT`, on a heap with a link.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/jira/sync", tag = "jira", security(("session" = [])),
    params(HeapParams),
    responses(
        (status = 200, body = JiraSyncDto),
        (status = 403, body = Problem),
        (status = 404, description = "`not_found`: no such heap, or the server has no Jira sync; `jira_not_linked`: the heap has no link", body = Problem),
        (status = 409, description = "`jira_sync_running`: a sync is running already", body = Problem),
        (status = 502, description = "`jira_unavailable`: the job failed on Jira, with its error", body = Problem),
    ))]
async fn sync_heap(State(state): State<AppState>, path: HeapPath) -> Result<Json<JiraSyncDto>, ApiError> {
    // In a task of its own: the client going away mustn't cut a push off between making an issue in Jira and storing
    // that it was made.
    let services = state.services.clone();
    let (principal, heap_id) = (path.principal, path.heap.heap_id);
    let PushSummary { pushed, failed, left } =
        tokio::spawn(async move { services.sync_jira(principal, heap_id).await })
            .await
            .map_err(|error| service::ServiceError::BlockingTask(error.to_string()))??;
    Ok(Json(JiraSyncDto { pushed, failed, left }))
}
