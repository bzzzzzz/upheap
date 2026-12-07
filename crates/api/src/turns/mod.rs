//! Sending an item to an agent, taking it back, letting the agents try again and asking for changes. Each answers with
//! the whole item.

use api_types::common::ItemDto;
use api_types::turns::{RedoTurnDto, SendToAgentDto};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use domain::{Timestamp, ValidationError};
use service::ServiceError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::dto::to_item_dto;
use crate::error::Problem;
use crate::extract::{ApiJson, ClientTimeZone, TimeZoneHeader};
use crate::paths::{ItemParams, ItemPath};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(send_to_agent, take_back))
        .routes(routes!(retry_turn))
        .routes(routes!(redo_turn))
}

/// Sends an open item to an agent: opens a turn with a `reach` and an optional `line`, and answers with the whole
/// item. Any member may. The turn goes to the item's `next_goal`, worked out from the item, unless the request picks
/// a `goal` from the item's `goal_choices`: a note as written may go straight to `defined`. A note as written sent
/// `all_the_way` opens at `defined` whichever goal it names, in one run. It needs no `If-Match`, and the item's
/// `version` doesn't change. It takes an `changed_at` instead: the `changed_at` of the item as the sender read it, and the send is refused as `item_changed` when someone else changed the item since (a send without it goes on whatever changed). An item with an open question may be sent: the turn opens, and the item waits as before.
/// A blocked item can't be sent until it is unblocked.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/turn", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader), request_body = SendToAgentDto,
    responses(
        (status = 201, body = ItemDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived`, `item_closed`, `turn_open` (an agent already has the item) or `heap_not_agents` (your agent doesn't take work from the item's heap; repeat with `accept_heap` to add it), `item_held` (an agent another person sent it to has the item; the title says whose; take it back first) or `item_changed` (someone else changed the item since `changed_at`; the title says what, and the `hint` is the item's `changed_at` now)", body = Problem),
        (status = 422, description = "Invalid fields: a `line` over 2,000 characters, a `reach` or `goal` this server doesn't know, or a `goal` the item can't be sent to", body = Problem),
    ))]
async fn send_to_agent(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<SendToAgentDto>,
) -> Result<(StatusCode, Json<ItemDto>), ApiError> {
    let send = body.to_turn_fields().map_err(ServiceError::from)?;
    let changed_at = to_changed_at(body.changed_at)?;
    let view = state
        .services
        .send_to_agent(path.principal, path.item_id, send, changed_at)
        .await?;
    Ok((StatusCode::CREATED, Json(to_item_dto(view, state.services.now(), &tz))))
}

/// Takes an item back from the agent that has it and answers with the whole item. An item with no open turn is
/// answered unchanged and nothing is recorded, so two clients taking back at once both succeed. The item's
/// `version` doesn't change.
#[utoipa::path(delete, path = "/teams/{team}/heaps/{heap}/items/{item}/turn", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader),
    responses(
        (status = 200, body = ItemDto),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived`", body = Problem),
    ))]
async fn take_back(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<ItemDto>, ApiError> {
    let view = state.services.take_back(path.principal, path.item_id).await?;
    Ok(Json(to_item_dto(view, state.services.now(), &tz)))
}

/// Lets the agents try again at an item whose turn is stuck (3 runs in a row failed) and answers with the whole item.
/// The count of failed runs goes back to 0, so the item is in the queue again, and `turn_retried` is recorded. Any
/// member who may edit items may. It needs no `If-Match`, and the item's `version` doesn't change. An item with no
/// open turn, or one that isn't stuck, is `turn_not_stuck`.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/turn/retry", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader),
    responses(
        (status = 200, body = ItemDto),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived` or `turn_not_stuck`, or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
    ))]
async fn retry_turn(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<ItemDto>, ApiError> {
    let view = state.services.retry_turn(path.principal, path.item_id).await?;
    Ok(Json(to_item_dto(view, state.services.now(), &tz)))
}

/// Asks for changes to the work an agent brought to a stable state short of done, and answers with the whole item.
/// The `line` says what is wrong and is required. The latest turn, which reached its goal, is marked redone; the item's
/// stage goes back to where that turn's first run found it (its kind is not changed back, and what the agent wrote
/// stays); and a new turn opens to the same goal with the line. `turn_redone` and `turn_opened` are recorded. Any
/// member who may edit items may; an agent in a run may not. It needs no `If-Match`, and the item's `version` changes
/// only when the stage does. It takes an `changed_at` as the send does, and is refused as `item_changed` the same way. An item with no reached turn to redo (one with an open turn, whose latest turn was taken
/// back or was redone already, or a reminder) is `nothing_to_redo`.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/turn/redo", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader), request_body = RedoTurnDto,
    responses(
        (status = 201, body = ItemDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived`, `item_closed`, `nothing_to_redo`, `heap_not_agents` (your agent doesn't take work from the item's heap; repeat with `accept_heap` to add it) or `item_changed` (someone else changed the item since `changed_at`; the `hint` is the item's `changed_at` now)", body = Problem),
        (status = 422, description = "A `line` that is blank or over 2,000 characters", body = Problem),
    ))]
async fn redo_turn(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<RedoTurnDto>,
) -> Result<(StatusCode, Json<ItemDto>), ApiError> {
    let line = body.to_line().map_err(ServiceError::from)?;
    let changed_at = to_changed_at(body.changed_at)?;
    let view = state
        .services
        .redo_turn(path.principal, path.item_id, line, body.accept_heap, changed_at)
        .await?;
    Ok((StatusCode::CREATED, Json(to_item_dto(view, state.services.now(), &tz))))
}

/// The request's `changed_at` as a time; one outside the range of times is invalid.
fn to_changed_at(millis: Option<i64>) -> Result<Option<Timestamp>, ServiceError> {
    millis
        .map(|ms| Timestamp::from_millis(ms).ok_or(ValidationError::TimestampOutOfRange))
        .transpose()
        .map_err(ServiceError::from)
}
