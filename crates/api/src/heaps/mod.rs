//! Heaps: reading, renaming, archiving and unarchiving them. New heaps are created under their team
//! (`POST /teams/{team}/heaps`).

use api_types::heaps::{
    AddAgentHeapQuery, ArchiveQuery, HeapActionDto, HeapDto, HeapLinkDto, HeapPatchDto, HeapPriorityRequestDto,
    HeapWeightsDto, HeapWeightsPatchDto, HeapWeightsResultDto, RemoveAgentHeapQuery,
};
use api_types::work::{AgentHeapChangeDto, HeldItemDto};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use domain::handle::Handle;
use domain::heap::{HeapPolicyPatch, HeapPriority, parse_links};
use domain::parameter::Weight;
use domain::text::{Context, Name};
use domain::validation::Field;
use domain::{HeapId, ParameterId, TagId, Version};
use service::ServiceError;
use service::agent_heaps::{AgentHeapChange, HeldItem};
use service::heaps::{HeapPatch, HeapWeightsView, ParameterWeightChange, WeightsChange};
use service::teams::HeapView;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::dto::{IfMatchHeader, to_agent_heap_dtos, to_item_origin_dto};
use crate::error::Problem;
use crate::jira::to_jira_link_dto;
use crate::extract::{ApiJson, ApiQuery, IfMatch, agent_name};
use crate::parameters::to_parameter_dto;
use crate::paths::{HeapParams, HeapPath};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_heap, update_heap))
        .routes(routes!(update_weights))
        .routes(routes!(set_heap_priority))
        .routes(routes!(set_default_heap, clear_default_heap))
        .routes(routes!(add_agent_heap, remove_agent_heap))
        .routes(routes!(archive_heap))
        .routes(routes!(unarchive_heap))
}

pub(crate) fn to_heap_dto(view: HeapView) -> HeapDto {
    let heap = view.heap;
    HeapDto {
        id: *heap.id.as_uuid(),
        team_id: *heap.team_id.as_uuid(),
        slug: heap.slug.to_string(),
        name: heap.name.as_str().to_owned(),
        context: heap.context.as_ref().map(|context| context.as_str().to_owned()),
        links: heap.links.iter().map(HeapLinkDto::from).collect(),
        agents_prepare: heap.agents_prepare,
        tag_order: heap.tag_order.iter().map(|id| *id.as_uuid()).collect(),
        archived_at: heap.archived_at.map(domain::Timestamp::as_millis),
        open_count: view.open_count,
        weights: HeapWeightsDto::from(&heap.policy),
        priority: view.priority.get(),
        version: heap.version.get(),
        parent_id: heap.parent_id.map(|id| *id.as_uuid()),
        origin: view.origin.map(to_item_origin_dto),
        jira_link: view.jira_link.map(to_jira_link_dto),
        allowed_actions: view.allowed_actions.into_iter().map(HeapActionDto::from).collect(),
    }
}

fn to_heap_patch(body: &HeapPatchDto) -> Result<HeapPatch, ServiceError> {
    Ok(HeapPatch {
        name: body.name.as_deref().map(Name::parse).transpose()?,
        slug: body
            .slug
            .as_deref()
            .map(|raw| Handle::parse(raw, Field::Slug))
            .transpose()?,
        context: match &body.context {
            None => None,
            Some(None) => Some(None),
            Some(Some(raw)) => Some(Context::parse(raw)?),
        },
        links: body
            .links
            .as_ref()
            .map(|links| {
                let pairs: Vec<(&str, &str)> = links
                    .iter()
                    .map(|link| (link.name.as_str(), link.url.as_str()))
                    .collect();
                parse_links(&pairs)
            })
            .transpose()?,
        agents_prepare: body.agents_prepare,
        parent: body.parent_id.map(|parent| parent.map(HeapId::from_uuid)),
    })
}

fn to_weights_change(body: &HeapWeightsPatchDto) -> Result<WeightsChange, ServiceError> {
    let weight = |raw: Option<i64>| raw.map(Weight::parse).transpose();
    let parameters = body
        .parameters
        .iter()
        .map(|change| {
            Ok(ParameterWeightChange {
                id: ParameterId::from_uuid(change.id),
                weight: Weight::parse(change.weight)?,
                version: Version::new(change.version),
            })
        })
        .collect::<Result<_, ServiceError>>()?;
    Ok(WeightsChange {
        heap: HeapPolicyPatch {
            need: weight(body.need)?,
            age: weight(body.age)?,
            deadline: weight(body.deadline)?,
            value: weight(body.value)?,
            tags: weight(body.tags)?,
        },
        tag_order: body
            .tag_order
            .as_ref()
            .map(|ids| ids.iter().copied().map(TagId::from_uuid).collect()),
        parameters,
    })
}

fn to_weights_dto(view: HeapWeightsView) -> HeapWeightsResultDto {
    let heap_id = view.heap.heap.id;
    HeapWeightsResultDto {
        heap: to_heap_dto(view.heap),
        parameters: view
            .parameters
            .into_iter()
            .map(|entry| to_parameter_dto(entry, heap_id))
            .collect(),
    }
}

#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}", tag = "heaps", security(("session" = [])),
    params(HeapParams),
    responses((status = 200, body = HeapDto), (status = 404, body = Problem)))]
async fn get_heap(State(state): State<AppState>, path: HeapPath) -> Result<Json<HeapDto>, ApiError> {
    let view = state.services.load_heap(path.principal, path.heap.heap_id).await?;
    Ok(Json(to_heap_dto(view)))
}

/// Renames the heap, changes its slug, writes its context and links, sets whether agents prepare new notes or puts it under
/// another heap of the team; send the heap's `version` in `If-Match`. The name, slug, context, links, `agents_prepare`
/// and `parent_id` need an admin. A body that sets a field the caller may not change is refused whole
/// with 403, and saves nothing. A save that changes nothing succeeds and keeps the version. The team's root heap (no
/// parent) follows the team's name and slug, so a new name or slug on it is refused.
#[utoipa::path(patch, path = "/teams/{team}/heaps/{heap}", tag = "heaps", security(("session" = [])),
    params(HeapParams, IfMatchHeader), request_body = HeapPatchDto,
    responses(
        (status = 200, body = HeapDto),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`version_conflict`, `heap_archived`, `handle_taken` (`field` `slug`), `root_heap_fixed` (a new name or slug on the root), or for `parent_id` `parent_archived`, `parent_cycle`, `heap_needs_parent` or `heap_tree_too_deep`", body = Problem),
        (status = 422, description = "Invalid fields, or `invalid_handle` with a `hint`", body = Problem),
        (status = 428, description = "`version_required`", body = Problem),
    ))]
async fn update_heap(
    State(state): State<AppState>,
    path: HeapPath,
    IfMatch(expected): IfMatch,
    ApiJson(body): ApiJson<HeapPatchDto>,
) -> Result<Json<HeapDto>, ApiError> {
    let view = state
        .services
        .update_heap(path.principal, path.heap.heap_id, to_heap_patch(&body)?, expected)
        .await?;
    Ok(Json(to_heap_dto(view)))
}

/// Sets the heap's weights and its parameters' weights in one transaction. Admins only; send the heap's `version` in
/// `If-Match`. The heap's version orders saves through here, even those that change only parameter weights, and
/// each listed parameter's `version` is checked too. A parameter's own edits are guarded by its version alone. Weights equal to the stored ones are skipped, and a request that changes
/// nothing succeeds. Any error saves nothing.
#[utoipa::path(patch, path = "/teams/{team}/heaps/{heap}/weights", tag = "heaps", security(("session" = [])),
    params(HeapParams, IfMatchHeader), request_body = HeapWeightsPatchDto,
    responses(
        (status = 200, body = HeapWeightsResultDto),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`version_conflict`, `heap_archived` or `parameter_archived`", body = Problem),
        (status = 422, description = "Invalid fields, `weight_out_of_range`, `duplicate_parameter`, `duplicate_tag`, `parameter_not_in_heap` or `tag_not_in_heap`", body = Problem),
        (status = 428, description = "`version_required`", body = Problem),
    ))]
async fn update_weights(
    State(state): State<AppState>,
    path: HeapPath,
    IfMatch(expected): IfMatch,
    ApiJson(body): ApiJson<HeapWeightsPatchDto>,
) -> Result<Json<HeapWeightsResultDto>, ApiError> {
    let view = state
        .services
        .update_weights(path.principal, path.heap.heap_id, to_weights_change(&body)?, expected)
        .await?;
    Ok(Json(to_weights_dto(view)))
}

/// Sets your own priority for the heap, 1 to 10 (1 until you set one): where several heaps are ordered together, its
/// items' scores are multiplied by it. Any role that may view the heap may set it, on an active or an archived heap;
/// nobody else sees it. It says what the priority should end up as, so no `If-Match`, and repeating it succeeds.
#[utoipa::path(put, path = "/teams/{team}/heaps/{heap}/priority", tag = "heaps", security(("session" = [])),
    params(HeapParams), request_body = HeapPriorityRequestDto,
    responses(
        (status = 200, body = HeapDto),
        (status = 404, body = Problem),
        (status = 422, description = "Invalid fields, or `priority_out_of_range`", body = Problem),
    ))]
async fn set_heap_priority(
    State(state): State<AppState>,
    path: HeapPath,
    ApiJson(body): ApiJson<HeapPriorityRequestDto>,
) -> Result<Json<HeapDto>, ApiError> {
    let priority = HeapPriority::parse(body.priority).map_err(ServiceError::from)?;
    let view = state
        .services
        .set_heap_priority(path.principal, path.heap.heap_id, priority)
        .await?;
    Ok(Json(to_heap_dto(view)))
}

/// Makes the heap your default heap, the one the web app opens on, replacing any other. Any role that may view the heap
/// may do it, on an active or an archived heap; nobody else sees it. Repeating it succeeds.
#[utoipa::path(put, path = "/teams/{team}/heaps/{heap}/default", tag = "heaps", security(("session" = [])),
    params(HeapParams),
    responses((status = 204), (status = 404, body = Problem)))]
async fn set_default_heap(State(state): State<AppState>, path: HeapPath) -> Result<StatusCode, ApiError> {
    state
        .services
        .set_default_heap(path.principal, path.heap.heap_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Clears your default heap if it is this heap. When your default is another heap, or none, it succeeds and changes
/// nothing. Access as for setting it.
#[utoipa::path(delete, path = "/teams/{team}/heaps/{heap}/default", tag = "heaps", security(("session" = [])),
    params(HeapParams),
    responses((status = 204), (status = 404, body = Problem)))]
async fn clear_default_heap(State(state): State<AppState>, path: HeapPath) -> Result<StatusCode, ApiError> {
    state
        .services
        .clear_default_heap(path.principal, path.heap.heap_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Adds the heap to your agents' heaps, the ones they take work from: your default set, or with `agent` the own heaps
/// of your agent of that name, which the call makes if it is new and brings back if it was removed. Any role that may
/// view the heap may do it, on an active or an archived heap; nobody else sees it. `changed` is false when the heap
/// was already in. Answers with the whole set written.
#[utoipa::path(put, path = "/teams/{team}/heaps/{heap}/agent", tag = "heaps", security(("session" = [])),
    params(HeapParams, AddAgentHeapQuery),
    responses(
        (status = 200, body = AgentHeapChangeDto),
        (status = 404, body = Problem),
        (status = 409, description = "`too_many_agents`: `agent` names a new agent and you have 50", body = Problem),
        (status = 422, description = "`invalid_fields`: `agent` is not a name a claim would accept", body = Problem),
    ))]
async fn add_agent_heap(
    State(state): State<AppState>,
    path: HeapPath,
    ApiQuery(query): ApiQuery<AddAgentHeapQuery>,
) -> Result<Json<AgentHeapChangeDto>, ApiError> {
    let agent = agent_name(query.agent.as_deref())?;
    let change = state
        .services
        .add_agent_heap(path.principal, path.heap.heap_id, agent.as_ref())
        .await?;
    Ok(Json(to_agent_heap_change_dto(&change)))
}

/// Takes the heap out of your agents' heaps: your default set, or with `agent` the own heaps of your agent of that name
/// (`404` if you have none). `changed` is false when it wasn't in. Access as for adding it. Answers with the whole set
/// written.
///
/// Without `take_back`, a heap where your agent holds items is not taken out: the answer has `changed: false` and
/// lists what would be taken back now (`taken_back`) and what finishes its run first (`finishing`). With `take_back`
/// the heap is taken out, the `taken_back` turns are taken back, and a turn in `finishing` is taken back when its
/// last run ends, unless the run ended the turn. The lists cover the heap and the heaps made from its items that the
/// rest of your agents' heaps (the default set and every agent's own heaps) don't reach, so a heap another set still
/// has takes nothing back.
#[utoipa::path(delete, path = "/teams/{team}/heaps/{heap}/agent", tag = "heaps", security(("session" = [])),
    params(HeapParams, RemoveAgentHeapQuery),
    responses(
        (status = 200, body = AgentHeapChangeDto),
        (status = 404, body = Problem),
        (status = 422, description = "`invalid_fields`: `agent` is not a name a claim would accept", body = Problem),
    ))]
async fn remove_agent_heap(
    State(state): State<AppState>,
    path: HeapPath,
    ApiQuery(query): ApiQuery<RemoveAgentHeapQuery>,
) -> Result<Json<AgentHeapChangeDto>, ApiError> {
    let agent = agent_name(query.agent.as_deref())?;
    let change = state
        .services
        .remove_agent_heap(path.principal, path.heap.heap_id, agent.as_ref(), query.take_back)
        .await?;
    Ok(Json(to_agent_heap_change_dto(&change)))
}

fn to_held_item_dto(held: &HeldItem) -> HeldItemDto {
    HeldItemDto {
        key: held.item.key.to_string(),
        title: held.item.title.as_str().to_owned(),
        team_slug: held.team.slug.to_string(),
        heap_slug: held.heap.slug.to_string(),
    }
}

pub(crate) fn to_agent_heap_change_dto(change: &AgentHeapChange) -> AgentHeapChangeDto {
    AgentHeapChangeDto {
        changed: change.changed,
        heaps: to_agent_heap_dtos(&change.heaps),
        taken_back: change.taken_back.iter().map(to_held_item_dto).collect(),
        finishing: change.finishing.iter().map(to_held_item_dto).collect(),
    }
}

/// Archives the heap, making it read-only for everyone. Admins only. Archiving an archived heap succeeds. A heap with
/// active heaps under it is refused with `heap_has_descendants`, which lists them in `descendants`; repeat with
/// `with_descendants=true` to archive them with it, each as one that came with this heap. The team's root heap
/// can't be archived (`root_heap_fixed`).
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/archive", tag = "heaps", security(("session" = [])),
    params(HeapParams, ArchiveQuery),
    responses(
        (status = 200, body = HeapDto),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_has_descendants`, with `descendants`, or `root_heap_fixed`", body = Problem),
    ))]
async fn archive_heap(
    State(state): State<AppState>,
    path: HeapPath,
    ApiQuery(query): ApiQuery<ArchiveQuery>,
) -> Result<Json<HeapDto>, ApiError> {
    let view = state
        .services
        .archive_heap(path.principal, path.heap.heap_id, query.with_descendants)
        .await?;
    Ok(Json(to_heap_dto(view)))
}

/// Makes an archived heap writable again, with the heaps that were archived with it. Admins only. Unarchiving an
/// active heap succeeds. A heap whose parent is archived is refused with `unarchive_parent_first`.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/unarchive", tag = "heaps", security(("session" = [])),
    params(HeapParams),
    responses(
        (status = 200, body = HeapDto),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`unarchive_parent_first`", body = Problem),
    ))]
async fn unarchive_heap(State(state): State<AppState>, path: HeapPath) -> Result<Json<HeapDto>, ApiError> {
    let view = state.services.unarchive_heap(path.principal, path.heap.heap_id).await?;
    Ok(Json(to_heap_dto(view)))
}
