//! The Jira account the server is set up with.

use api_types::jira::{JiraAccountDto, JiraCheckDto, JiraDto};
use axum::Json;
use axum::extract::State;
use service::jira::JiraView;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::extract::CurrentUser;
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_jira))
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
