//! The teams the signed-in user blocked from adding them: listing the blocks and lifting one. A block is made by
//! leaving a team (`POST /teams/{team}/leave`).

use api_types::me::{TeamAddBlockDto, TeamAddBlockListDto, TeamRefDto};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use domain::TeamId;
use domain::due::describe_date;
use jiff::tz::TimeZone;
use serde::Deserialize;
use service::teams::TeamAddBlock;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::error::Problem;
use crate::extract::{ApiPath, ClientTimeZone, CurrentUser, TimeZoneHeader};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(list_team_blocks, lift_team_block))
}

/// `{team}` in the block's path.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct TeamBlockParams {
    /// The blocked team's `id`, from the list. An ID, not the slug: the caller is out of the team, can't look its
    /// slug up, and the slug can change.
    team: Uuid,
}

fn to_team_add_block_dto(block: TeamAddBlock, as_of: domain::Timestamp, tz: &TimeZone) -> TeamAddBlockDto {
    TeamAddBlockDto {
        team: TeamRefDto {
            id: *block.team.id.as_uuid(),
            slug: block.team.slug.as_str().to_owned(),
            name: block.team.name.as_str().to_owned(),
        },
        created_at: block.created_at.as_millis(),
        created_label: describe_date(block.created_at, as_of, tz),
    }
}

/// The teams the caller blocked from adding them, newest first.
#[utoipa::path(get, path = "/me/team-blocks", tag = "me", security(("session" = [])), params(TimeZoneHeader),
    responses(
        (status = 200, body = TeamAddBlockListDto),
        (status = 401, description = "`unauthenticated`", body = Problem),
    ))]
async fn list_team_blocks(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<TeamAddBlockListDto>, ApiError> {
    let blocks = state.services.list_team_blocks(principal).await?;
    let as_of = state.services.now();
    Ok(Json(TeamAddBlockListDto {
        blocks: blocks
            .into_iter()
            .map(|block| to_team_add_block_dto(block, as_of, &tz))
            .collect(),
    }))
}

/// Lifts the caller's block on a team, so it can add them again. Succeeds when there was no block.
#[utoipa::path(delete, path = "/me/team-blocks/{team}", tag = "me", security(("session" = [])),
    params(TeamBlockParams),
    responses(
        (status = 204, description = "Lifted, or there was no block"),
        (status = 401, description = "`unauthenticated`", body = Problem),
        (status = 403, description = "`csrf_header_missing`", body = Problem),
    ))]
async fn lift_team_block(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ApiPath(TeamBlockParams { team }): ApiPath<TeamBlockParams>,
) -> Result<StatusCode, ApiError> {
    state
        .services
        .lift_team_block(principal, TeamId::from_uuid(team))
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
