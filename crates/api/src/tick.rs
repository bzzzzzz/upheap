//! The scheduled tick, served at `/internal/tick` when the operator set a token.
//!
//! Like SCIM, it is outside `/api/v1` and `openapi.json`: the only client is the operator's scheduler, with the
//! operator's token and not a user's, so the CSRF layer of `/api/v1` doesn't apply.

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::post;
use axum::{Json, Router};
use serde::Serialize;
use service::ServiceError;
use service::tick::{JobOutcome, TickReport};

use crate::{ApiError, AppState};

/// The route, behind the bearer token check.
pub(crate) fn routes(state: &AppState) -> Router<AppState> {
    Router::new()
        .route("/internal/tick", post(tick))
        .route_layer(middleware::from_fn_with_state(state.clone(), authenticate))
}

/// Refuses a request that doesn't carry the operator's token as `Authorization: Bearer <token>`.
async fn authenticate(State(state): State<AppState>, request: Request, next: Next) -> Result<Response, ApiError> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    state
        .services
        .tick_authenticate(token)
        .map_err(|_| ApiError::from(ServiceError::Unauthenticated))?;
    Ok(next.run(request).await)
}

/// What a tick did: internal, so not in `api-types`.
#[derive(Serialize)]
struct TickBody {
    jobs: Vec<JobBody>,
}

#[derive(Serialize)]
struct JobBody {
    name: &'static str,
    outcome: &'static str,
    error: Option<String>,
}

impl From<TickReport> for TickBody {
    fn from(report: TickReport) -> Self {
        Self {
            jobs: report
                .jobs
                .into_iter()
                .map(|job| JobBody {
                    name: job.name,
                    outcome: match job.outcome {
                        JobOutcome::Ran => "ran",
                        JobOutcome::Failed => "failed",
                        JobOutcome::Busy => "busy",
                    },
                    error: job.error,
                })
                .collect(),
        }
    }
}

/// Runs the jobs. The body is ignored.
async fn tick(State(state): State<AppState>) -> Json<TickBody> {
    Json(state.services.run_tick().await.into())
}
