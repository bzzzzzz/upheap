//! The agent's queue and its runs: what to work on next, claiming it, and how a run ends.
//!
//! An agent writes to its item with the `Upheap-Run` header, which the
//! extractor reads (`extract.rs`).

use api_types::work::{
    ClaimDto, ClaimRequestDto, FinishRequestDto, FireWatchRequestDto, HandBackRequestDto, NewCommentsDto,
    QueuedItemDto, ReachedRequestDto, ReviewFinishRequestDto, RunDto, RunReviewDto, WaitingInHeapDto, WatchDto,
    WatchRequestDto, WatchesDto, WorkItemDto, WorkNextDto, WorkQueueDto,
};
use axum::Json;
use axum::extract::{FromRequestParts, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use domain::item::Stage;
use domain::oauth::DeviceName;
use domain::run::{
    PullRequestLink, REVIEW_MAX_LINKS, RunLink, RunResult, check_tool_times, cut_failure, cut_tool_text, parse_cost_usd,
};
use domain::validation::Field;
use domain::{RunId, Timestamp, TurnId, ValidationError};
use serde::Deserialize;
use service::ServiceError;
use service::work::{RunView, WaitingInHeap, WorkItem};
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::dto::{to_comment_dto, to_item_heap_dto};
use crate::error::Problem;
use crate::extract::{ApiJson, ApiPath, ApiQuery, ClientTimeZone, CurrentUser, TimeZoneHeader, agent_name};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(next_item))
        .routes(routes!(queue_items))
        .routes(routes!(claim_run))
        .routes(routes!(heartbeat))
        .routes(routes!(new_comments))
        .routes(routes!(reached))
        .routes(routes!(hand_back))
        .routes(routes!(watch))
        .routes(routes!(list_watches))
        .routes(routes!(fire_watch))
        .routes(routes!(finish_run))
        .routes(routes!(start_review))
        .routes(routes!(finish_review))
}

/// The heaps to look for work in.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct NextQuery {
    /// Up to 20 heaps, each `team/heap` by slug, separated by commas. A heap named twice counts once. None means all
    /// your agent's heaps; a named heap outside them gives no work.
    #[param(example = "ops/backlog,ops/infra")]
    #[serde(default)]
    heaps: String,
    /// The agent's name, the host the loop runs on. Its working set is where the queue comes from: its own heaps if it
    /// has any, else your default set. None, blank or unknown uses the default set; one a claim would refuse is `422`.
    /// Never makes an agent.
    #[serde(default)]
    agent: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct RunParams {
    /// The run's ID, from the claim.
    run: String,
}

/// `{run}`: a run, by its ID, as the caller's. Whether it exists and is theirs is the service's to say.
struct RunPath {
    principal: service::Principal,
    run_id: RunId,
}

impl FromRequestParts<AppState> for RunPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let CurrentUser(principal) = CurrentUser::from_request_parts(parts, state).await?;
        let ApiPath(params) = ApiPath::<RunParams>::from_request_parts(parts, state).await?;
        let run_id = Uuid::parse_str(&params.run)
            .map(RunId::from_uuid)
            .map_err(|_| ServiceError::NotFound)?;
        Ok(Self { principal, run_id })
    }
}

fn waiting_dtos(waiting: &[WaitingInHeap]) -> Vec<WaitingInHeapDto> {
    waiting
        .iter()
        .map(|in_heap| WaitingInHeapDto {
            heap: to_item_heap_dto(&in_heap.heap, &in_heap.team),
            count: in_heap.count,
        })
        .collect()
}

fn work_item_dto(work: &WorkItem) -> WorkItemDto {
    WorkItemDto {
        id: *work.item.id.as_uuid(),
        key: work.item.key.to_string(),
        title: work.item.title.as_str().to_owned(),
        kind: work.item.kind.into(),
        stage: work.item.stage.into(),
        heap: to_item_heap_dto(&work.heap, &work.team),
        goal: work.turn.goal.into(),
        reach: work.turn.reach.into(),
        line: work.turn.line.as_ref().map(|line| line.as_str().to_owned()),
        runs: work.runs,
        started: work.started,
        failed_runs: work.turn.failed_runs,
    }
}

fn run_dto(view: &RunView) -> RunDto {
    let run = &view.run;
    let ended = run.ended.as_ref();
    RunDto {
        id: *run.id.as_uuid(),
        item: work_item_dto(&view.work),
        started_at: run.started_at.as_millis(),
        heard_at: run.heard_at.as_millis(),
        from_stage: run.from_stage.into(),
        ended_at: ended.map(|ended| ended.at.as_millis()),
        end: ended.map(|ended| ended.end.into()),
        result: ended.and_then(|ended| ended.result.as_ref().map(|result| result.as_str().to_owned())),
        links: ended
            .map(|ended| ended.links.iter().map(|link| link.as_str().to_owned()).collect())
            .unwrap_or_default(),
        failure: ended.and_then(|ended| ended.failure.clone()),
        cost_usd: run.cost_micro_usd.map(crate::dto::micro_usd_to_usd),
        review: run.review.as_ref().map(|review| RunReviewDto {
            started_at: review.started_at.as_millis(),
            ended_at: review.ended_at.map(Timestamp::as_millis),
            cost_usd: review.cost_micro_usd.map(crate::dto::micro_usd_to_usd),
            model: review.model.clone(),
            failure: review.failure.clone(),
            links: review.links.iter().map(|link| link.as_str().to_owned()).collect(),
        }),
    }
}

/// A tool time sent as UTC milliseconds.
fn parse_tool_time(millis: i64) -> Result<Timestamp, ServiceError> {
    Timestamp::from_millis(millis).ok_or_else(|| ValidationError::TimestampOutOfRange.into())
}

/// The first item of the queue over some heaps (none means your agent's heaps), and how many items wait for the person.
/// Read-only: nothing is claimed. The queue holds only turns you opened, in your agent's heaps. An item is in the queue
/// when it is open and not blocked, in an active heap, has an open turn that isn't stuck, has no open question, and has
/// no live run. Items come by their score in their own heap's ranking times your priority for that heap, times 3 when a
/// run has already worked on this send of the item: its open turn, or an earlier stage of the same all-the-way send or
/// the note it was split from (started work goes on first), highest first, then by heap name and the item's position.
/// Any member who may edit items in every given heap may ask.
#[utoipa::path(get, path = "/work/next", tag = "work", security(("session" = [])),
    params(NextQuery),
    responses(
        (status = 200, body = WorkNextDto),
        (status = 400, description = "`invalid_query` or `invalid_header`", body = Problem),
        (status = 403, description = "`forbidden`: the caller can't edit items in a given heap", body = Problem),
        (status = 404, description = "A heap outside the caller's teams", body = Problem),
        (status = 409, description = "`heap_archived`", body = Problem),
        (status = 422, description = "`invalid_fields`: (`field` `heaps`) more than 20, or one that isn't `team/heap`; (`field` `agent`) a name a claim would refuse", body = Problem),
    ))]
async fn next_item(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiQuery(query): ApiQuery<NextQuery>,
) -> Result<Json<WorkNextDto>, ApiError> {
    let heaps = split_heaps(&query.heaps);
    let queue = state
        .services
        .queue_for_agent(
            principal,
            &heaps,
            agent_name(query.agent.as_deref())?.as_ref().map(DeviceName::as_str),
        )
        .await?;
    Ok(Json(WorkNextDto {
        item: queue.items.first().map(|queued| work_item_dto(&queued.work)),
        waiting_count: queue.waiting_count,
        waiting: waiting_dtos(&queue.waiting),
    }))
}

/// The whole queue `GET /work/next` takes the first of (only turns you opened, in your agent's heaps), in the same
/// order, with why each item stands where it does: its position in its heap's list, your priority for that heap,
/// whether it is started work, and whether its last run was cut off by the usage limit. Read-only: nothing is claimed.
/// Any member who may edit items in every given heap may ask.
#[utoipa::path(get, path = "/work/queue", tag = "work", security(("session" = [])),
    params(NextQuery),
    responses(
        (status = 200, body = WorkQueueDto),
        (status = 400, description = "`invalid_query` or `invalid_header`", body = Problem),
        (status = 403, description = "`forbidden`: the caller can't edit items in a given heap", body = Problem),
        (status = 404, description = "A heap outside the caller's teams", body = Problem),
        (status = 409, description = "`heap_archived`", body = Problem),
        (status = 422, description = "`invalid_fields`: (`field` `heaps`) more than 20, or one that isn't `team/heap`; (`field` `agent`) a name a claim would refuse", body = Problem),
    ))]
async fn queue_items(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiQuery(query): ApiQuery<NextQuery>,
) -> Result<Json<WorkQueueDto>, ApiError> {
    let heaps = split_heaps(&query.heaps);
    let queue = state
        .services
        .queue_for_agent(
            principal,
            &heaps,
            agent_name(query.agent.as_deref())?.as_ref().map(DeviceName::as_str),
        )
        .await?;
    Ok(Json(WorkQueueDto {
        items: queue
            .items
            .iter()
            .map(|queued| QueuedItemDto {
                item: work_item_dto(&queued.work),
                state: queued.work.item.state.kind().into(),
                heap_position: queued.heap_position,
                heap_priority: queued.heap_priority.get(),
                limited: queued.limited,
            })
            .collect(),
        waiting_count: queue.waiting_count,
        waiting: waiting_dtos(&queue.waiting),
    }))
}

/// `?heaps=` as a list: split on commas and trimmed. Nothing at all is an empty list.
fn split_heaps(raw: &str) -> Vec<String> {
    if raw.trim().is_empty() {
        return Vec::new();
    }
    raw.split(',').map(|heap| heap.trim().to_owned()).collect()
}

/// Claims the next item of the queue over some heaps (none means your agent's heaps) and starts a run on it, as `GET
/// /work/next` chooses, under the locks of every given heap. Before choosing, it writes every run on those heaps that
/// nobody has heard from for 30 minutes as failed. The run belongs to the caller; another user who uses its ID gets
/// `404`. `201` with the run, or `200` with `run` `null` when nothing waits for an agent. A claim is not audited: runs
/// are their own record. A claim that names an `agent` makes it when it is new and sets when it last claimed, whether or
/// not a run starts, and the run is recorded as the agent's.
#[utoipa::path(post, path = "/work/runs", tag = "work", security(("session" = [])),
    request_body = ClaimRequestDto,
    responses(
        (status = 201, description = "A run started", body = ClaimDto),
        (status = 200, description = "Nothing to claim: `run` is `null`", body = ClaimDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 403, description = "`forbidden`, or from inside a run `run_forbidden`", body = Problem),
        (status = 404, description = "A heap outside the caller's teams", body = Problem),
        (status = 409, description = "`heap_archived`, or `too_many_agents`: `agent` names a new agent and you have 50", body = Problem),
        (status = 422, description = "`invalid_fields` (`field` `heaps` or `agent`)", body = Problem),
    ))]
async fn claim_run(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiJson(body): ApiJson<ClaimRequestDto>,
) -> Result<(StatusCode, Json<ClaimDto>), ApiError> {
    let agent = agent_name(body.agent.as_deref())?;
    let claim = state.services.claim_run(principal, &body.heaps, agent).await?;
    let status = if claim.run.is_some() {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(ClaimDto {
            run: claim.run.as_ref().map(run_dto),
            waiting_count: claim.waiting_count,
            waiting: waiting_dtos(&claim.waiting),
        }),
    ))
}

/// Says the run is still going: it was heard from now. A run that nobody hears from for 30 minutes, by a heartbeat or
/// a write made in it, lapses.
#[utoipa::path(post, path = "/work/runs/{run}/heartbeat", tag = "work", security(("session" = [])),
    params(RunParams),
    responses(
        (status = 204, description = "Heard"),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_over`: the run has ended or lapsed, or its turn was taken back", body = Problem),
    ))]
async fn heartbeat(State(state): State<AppState>, path: RunPath) -> Result<StatusCode, ApiError> {
    state.services.heartbeat(path.principal, path.run_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The comments the run's person wrote on its item since the run was last shown any, in number order, marked shown:
/// each is returned once. The person is whoever the run belongs to; comments an agent wrote in a run are never
/// returned. A run that has ended or lapsed gets none. A run starts having been shown the comments its item had at
/// the claim. An end write (`reached`, `hand-back`, `watch`, a question) made in the run is refused as
/// `unshown_comments` while a comment is unshown, and the refusal shows it.
#[utoipa::path(post, path = "/work/runs/{run}/new-comments", tag = "work", security(("session" = [])),
    params(RunParams, TimeZoneHeader),
    responses(
        (status = 200, body = NewCommentsDto),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
    ))]
async fn new_comments(
    State(state): State<AppState>,
    path: RunPath,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<NewCommentsDto>, ApiError> {
    let view = state.services.new_comments(path.principal, path.run_id).await?;
    let now = state.services.now();
    Ok(Json(NewCommentsDto {
        key: view.key.to_string(),
        comments: view
            .comments
            .into_iter()
            .map(|comment| to_comment_dto(comment, now, &tz))
            .collect(),
    }))
}

/// Says the run reached the turn's goal. The item is checked as it is now: `with_context` needs an open item with a
/// description and no open question; `defined` needs an open task with a description, a step that isn't dropped and no
/// open question; `done` never passes until reviews exist. On a pass the run ends as `reached`, the turn ends, the
/// item's stage becomes the goal, and `turn_reached` is recorded. A `stage` past the goal of a turn to `with_context`
/// (`defined`) checks the item against that stage instead and moves it there; any other `stage` is refused. A turn
/// sent all the way opens the next turn at once, recorded as `turn_opened`. A miss is `not_reached` and names the
/// first condition missed; the run stays live, so the agent can fix the item and say it again.
#[utoipa::path(post, path = "/work/runs/{run}/reached", tag = "work", security(("session" = [])),
    params(RunParams), request_body = ReachedRequestDto,
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_over`: the run has ended or lapsed, or its turn was taken back; or `unshown_comments`: the person commented while the run worked, and the refusal's title shows it", body = Problem),
        (status = 422, description = "`not_reached`, or invalid fields: a `result` that is empty or over 2,000 characters, more than 10 `links`, a link that isn't an absolute `http` or `https` address, or a `stage` that is below the turn's goal or given for a turn to `done`", body = Problem),
    ))]
async fn reached(
    State(state): State<AppState>,
    path: RunPath,
    ApiJson(body): ApiJson<ReachedRequestDto>,
) -> Result<Json<RunDto>, ApiError> {
    let result = RunResult::parse(&body.result).map_err(ServiceError::from)?;
    let links = RunLink::parse_all(&body.links).map_err(ServiceError::from)?;
    let stage = body
        .stage
        .map(Stage::try_from)
        .transpose()
        .map_err(ServiceError::from)?;
    let view = state
        .services
        .reached(path.principal, path.run_id, result, links, stage)
        .await?;
    Ok(Json(run_dto(&view)))
}

/// Says the run has nothing to do and the turn's goal needn't be reached, such as when the work was done elsewhere.
/// An item that already has what the goal needs is `reached`, not handed back. The run ends as `handed_back` with
/// the reason as its result, the turn ends as handed back, and `turn_handed_back` is recorded. It is not a failure: the item's stage doesn't change, no next turn opens, and the
/// item is the person's again.
#[utoipa::path(post, path = "/work/runs/{run}/hand-back", tag = "work", security(("session" = [])),
    params(RunParams), request_body = HandBackRequestDto,
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_over`: the run has ended or lapsed, or its turn was taken back; or `unshown_comments`", body = Problem),
        (status = 422, description = "`field_empty` or `field_too_long` (`field` `reason`): empty or over 2,000 characters", body = Problem),
    ))]
async fn hand_back(
    State(state): State<AppState>,
    path: RunPath,
    ApiJson(body): ApiJson<HandBackRequestDto>,
) -> Result<Json<RunDto>, ApiError> {
    let reason = RunResult::parse_reason(&body.reason).map_err(ServiceError::from)?;
    let view = state.services.hand_back(path.principal, path.run_id, reason).await?;
    Ok(Json(run_dto(&view)))
}

/// Says the run waits on its own pull request, such as for CI or a bot's review, and needn't stay live. The run ends as
/// `watching`, with the address as its one link; it is not a failure, and the turn's failed runs are set back to 0. The
/// turn stays open with a watch since now, and `turn_watching` is recorded. The item is out of the queue and not
/// waiting for the person until the loop fires the watch, and its agent state is `watching`. Refused with
/// `watch_while_asking` when the item has an open question (an open review request too): it waits for the person then,
/// and nothing is written.
#[utoipa::path(post, path = "/work/runs/{run}/watch", tag = "work", security(("session" = [])),
    params(RunParams), request_body = WatchRequestDto,
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_over`: the run has ended or lapsed, or its turn was taken back; `watch_while_asking`; or `unshown_comments`", body = Problem),
        (status = 422, description = "`field_empty`, `field_too_long` or `field_invalid` (`field` `url`): not an `http` or `https` address of a pull request, `/<owner>/<repo>/pull/<number>`", body = Problem),
    ))]
async fn watch(
    State(state): State<AppState>,
    path: RunPath,
    ApiJson(body): ApiJson<WatchRequestDto>,
) -> Result<Json<RunDto>, ApiError> {
    let url = PullRequestLink::parse(&body.url).map_err(ServiceError::from)?;
    let view = state.services.watch(path.principal, path.run_id, url).await?;
    Ok(Json(run_dto(&view)))
}

/// Every open watch on a turn you opened, on an open item in the given heaps, and the heaps made from their items, as
/// `GET /work/queue` reads them: the turn, the item's key, title and heap, the pull request and when the watch began.
/// What the loop checks. Read-only. Any member who may edit items in every given heap may ask.
#[utoipa::path(get, path = "/work/watches", tag = "work", security(("session" = [])),
    params(NextQuery),
    responses(
        (status = 200, body = WatchesDto),
        (status = 400, description = "`invalid_query` or `invalid_header`", body = Problem),
        (status = 403, description = "`forbidden`: the caller can't edit items in a given heap", body = Problem),
        (status = 404, description = "A heap outside the caller's teams", body = Problem),
        (status = 409, description = "`heap_archived`", body = Problem),
        (status = 422, description = "`invalid_fields`: (`field` `heaps`) more than 20, or one that isn't `team/heap`; (`field` `agent`) a name a claim would refuse", body = Problem),
    ))]
async fn list_watches(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiQuery(query): ApiQuery<NextQuery>,
) -> Result<Json<WatchesDto>, ApiError> {
    let heaps = split_heaps(&query.heaps);
    let watches = state
        .services
        .list_watches(
            principal,
            &heaps,
            agent_name(query.agent.as_deref())?.as_ref().map(DeviceName::as_str),
        )
        .await?;
    Ok(Json(WatchesDto {
        watches: watches
            .iter()
            .map(|view| WatchDto {
                turn_id: *view.turn.id.as_uuid(),
                key: view.item.key.to_string(),
                title: view.item.title.as_str().to_owned(),
                heap: to_item_heap_dto(&view.heap, &view.team),
                url: view.watch.url.as_str().to_owned(),
                since: view.watch.since.as_millis(),
            })
            .collect(),
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct WatchParams {
    /// The watching turn's ID, from `GET /work/watches`.
    turn: String,
}

/// Fires the watch of a turn: under the heap's lock, when the turn is open and has a watch, clears it and adds a
/// comment on the item as the caller, outside any run: `Back from watching <url>:`, a blank line, then `what`. No audit
/// entry of its own: the comment's is recorded. The item is in the queue again at its ranked place. Any member who may
/// edit items in the heap may fire.
#[utoipa::path(post, path = "/work/watches/{turn}/fire", tag = "work", security(("session" = [])),
    params(WatchParams), request_body = FireWatchRequestDto,
    responses(
        (status = 204, description = "Fired"),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 403, description = "`forbidden`, or from inside a run `run_forbidden`", body = Problem),
        (status = 404, description = "No such turn, or not in the caller's teams", body = Problem),
        (status = 409, description = "`watch_over`: the turn has ended or has no watch, and nothing was written; or `heap_archived`, or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
        (status = 422, description = "`field_empty` or `field_too_long` (`field` `what`, or `body` when the whole comment is too long)", body = Problem),
    ))]
async fn fire_watch(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiPath(params): ApiPath<WatchParams>,
    ApiJson(body): ApiJson<FireWatchRequestDto>,
) -> Result<StatusCode, ApiError> {
    let turn_id = Uuid::parse_str(&params.turn)
        .map(TurnId::from_uuid)
        .map_err(|_| ServiceError::NotFound)?;
    state.services.fire_watch(principal, turn_id, &body.what).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Ends the run if it hasn't ended, and records what it cost; a loop calls it when the agent tool exits. A run that
/// asked questions ends as `asked`; one sent with `limited` (the agent tool hit the account's usage limit) ends as
/// `limited` and is no failure; any other ends as `failed`, with `failure` or a default text, and counts toward a
/// stuck turn. A run nobody heard from for 30 minutes ends as `failed` whatever is sent. A run that has ended keeps
/// its end, and only the cost is recorded. The cost is set once: sending it for a run that has one is `run_cost_recorded`.
/// The tool's start and exit times are each set once too, but sending them again changes nothing and is no error.
/// The tool and the model, each trimmed and cut to 100 characters, replace what was recorded and are never refused.
/// `limit_resets_at` and `limit_window` are kept only for a run this request ends as `limited`, and ignored otherwise;
/// the window is trimmed and cut like the tool.
#[utoipa::path(post, path = "/work/runs/{run}/finish", tag = "work", security(("session" = [])),
    params(RunParams), request_body = FinishRequestDto,
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_cost_recorded`: the cost was already set", body = Problem),
        (status = 422, description = "`invalid_fields` (`field` `cost_usd`): not a number from 0 to 1,000,000; or (`field` `tool_ended_at`) before `tool_started_at`; `timestamp_out_of_range`", body = Problem),
    ))]
async fn finish_run(
    State(state): State<AppState>,
    path: RunPath,
    ApiJson(body): ApiJson<FinishRequestDto>,
) -> Result<Json<RunDto>, ApiError> {
    let cost = body
        .cost_usd
        .map(parse_cost_usd)
        .transpose()
        .map_err(ServiceError::from)?;
    let tool_started_at = body.tool_started_at.map(parse_tool_time).transpose()?;
    let tool_ended_at = body.tool_ended_at.map(parse_tool_time).transpose()?;
    check_tool_times(tool_started_at, tool_ended_at).map_err(ServiceError::from)?;
    let failure = body.failure.as_deref().and_then(cut_failure);
    let tool = body.tool.as_deref().and_then(cut_tool_text);
    let model = body.model.as_deref().and_then(cut_tool_text);
    let limit_resets_at = body.limit_resets_at.map(parse_tool_time).transpose()?;
    let limit_window = body.limit_window.as_deref().and_then(cut_tool_text);
    let view = state
        .services
        .finish_run(
            path.principal,
            path.run_id,
            cost,
            tool_started_at,
            tool_ended_at,
            tool,
            model,
            failure,
            body.limited,
            limit_resets_at,
            limit_window,
        )
        .await?;
    Ok(Json(run_dto(&view)))
}

/// Starts the review of a run that has ended: a short second pass that may add items linked to the run, which a run
/// that ended may no longer do. Allowed once per run, within an hour of its end, for any end (`reached`, `asked`,
/// `failed`, `limited`, `taken_back`, `handed_back`, `watching`). Items are then added with the `Upheap-Review` header
/// naming the run, for 30 minutes or until the review finishes: only `POST` of an item, with a context, no reminder, no
/// send, and a need up to the run's item's. Only the run's own user, while they may still edit items in its heap, may
/// start it, and not from inside a run or a review.
#[utoipa::path(post, path = "/work/runs/{run}/review", tag = "work", security(("session" = [])),
    params(RunParams),
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_header`", body = Problem),
        (status = 403, description = "`run_forbidden`: sent with `Upheap-Run` or `Upheap-Review`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`run_not_ended`: the run hasn't ended; `review_too_late`: it ended more than an hour ago; `review_started`: it already has a review", body = Problem),
    ))]
async fn start_review(State(state): State<AppState>, path: RunPath) -> Result<Json<RunDto>, ApiError> {
    let view = state.services.start_review(path.principal, path.run_id).await?;
    Ok(Json(run_dto(&view)))
}

/// Finishes the review of a run, and records what it cost, the model, why it failed and the links it left. Allowed after
/// the 30 minutes: it only records. Called by the loop without the `Upheap-Review` header, which would refuse it.
/// `model` and `failure` are cut as `finish` cuts them, and are never refused. Each link must be an `https` address.
#[utoipa::path(post, path = "/work/runs/{run}/review/finish", tag = "work", security(("session" = [])),
    params(RunParams), request_body = ReviewFinishRequestDto,
    responses(
        (status = 200, body = RunDto),
        (status = 400, description = "`invalid_body`", body = Problem),
        (status = 403, description = "`run_forbidden`: sent with `Upheap-Run` or `Upheap-Review`", body = Problem),
        (status = 404, description = "No such run, or not the caller's", body = Problem),
        (status = 409, description = "`review_over`: the run has no review, or its review is finished", body = Problem),
        (status = 422, description = "`invalid_fields` (`field` `cost_usd`): not a number from 0 to 1,000,000; (`field` `links`) more than 3, or one that isn't an `https` address", body = Problem),
    ))]
async fn finish_review(
    State(state): State<AppState>,
    path: RunPath,
    ApiJson(body): ApiJson<ReviewFinishRequestDto>,
) -> Result<Json<RunDto>, ApiError> {
    let cost = body
        .cost_usd
        .map(parse_cost_usd)
        .transpose()
        .map_err(ServiceError::from)?;
    let links = parse_review_links(&body.links)?;
    let model = body.model.as_deref().and_then(cut_tool_text);
    let failure = body.failure.as_deref().and_then(cut_failure);
    let view = state
        .services
        .finish_review(path.principal, path.run_id, cost, model, failure, links)
        .await?;
    Ok(Json(run_dto(&view)))
}

/// A review's links: at most [`REVIEW_MAX_LINKS`], each a [`RunLink`] with the `https` scheme, which a link of a run
/// that reached need not have.
fn parse_review_links(raw: &[String]) -> Result<Vec<RunLink>, ServiceError> {
    let invalid = || ServiceError::from(ValidationError::FieldInvalid { field: Field::Links });
    if raw.len() > REVIEW_MAX_LINKS {
        return Err(invalid());
    }
    raw.iter()
        .map(|link| {
            let link = RunLink::parse(link).map_err(ServiceError::from)?;
            match link.as_str().get(..8) {
                Some(scheme) if scheme.eq_ignore_ascii_case("https://") => Ok(link),
                _ => Err(invalid()),
            }
        })
        .collect()
}
