//! The signed-in user's notifications: listing them and acknowledging one or all.

use api_types::me::TeamRefDto;
use api_types::notifications::{
    NotificationDto, NotificationKindDto, NotificationsDto, TeamAddedDto, TeamMembershipDto,
};
use axum::Json;
use axum::extract::State;
use domain::NotificationId;
use domain::due::describe_ago;
use jiff::tz::TimeZone;
use serde::Deserialize;
use service::notifications::{NotificationSubject, NotificationView, NotificationsView, TeamMembership};
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::error::Problem;
use crate::extract::{ApiPath, ClientTimeZone, CurrentUser, TimeZoneHeader};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_notifications))
        .routes(routes!(acknowledge_notification))
        .routes(routes!(acknowledge_all_notifications))
}

/// `{notification}` in the acknowledge path.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct NotificationParams {
    /// One of the caller's notifications, by `id`.
    notification: Uuid,
}

fn to_notification_dto(view: NotificationView, as_of: domain::Timestamp, tz: &TimeZone) -> NotificationDto {
    let (kind, team_added) = match view.subject {
        NotificationSubject::TeamAdded {
            team,
            actor,
            membership,
        } => (
            NotificationKindDto::TeamAdded,
            Some(TeamAddedDto {
                team: TeamRefDto {
                    id: *team.id.as_uuid(),
                    slug: team.slug.as_str().to_owned(),
                    name: team.name.as_str().to_owned(),
                },
                actor: (&actor).into(),
                membership: match membership {
                    TeamMembership::Member => TeamMembershipDto::Member,
                    TeamMembership::Left => TeamMembershipDto::Left,
                    TeamMembership::Removed => TeamMembershipDto::Removed,
                },
            }),
        ),
    };
    NotificationDto {
        id: *view.id.as_uuid(),
        kind,
        created_at: view.created_at.as_millis(),
        created_label: describe_ago(view.created_at, as_of, tz),
        acknowledged_at: view.acknowledged_at.map(domain::Timestamp::as_millis),
        team_added,
    }
}

fn to_notifications_dto(view: NotificationsView, as_of: domain::Timestamp, tz: &TimeZone) -> NotificationsDto {
    NotificationsDto {
        unacknowledged: view.unacknowledged,
        rows: view
            .rows
            .into_iter()
            .map(|row| to_notification_dto(row, as_of, tz))
            .collect(),
    }
}

/// The caller's notifications: how many are unacknowledged, and the latest 50.
#[utoipa::path(get, path = "/me/notifications", tag = "me", security(("session" = [])), params(TimeZoneHeader),
    responses(
        (status = 200, body = NotificationsDto),
        (status = 401, description = "`unauthenticated`", body = Problem),
    ))]
async fn list_notifications(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<NotificationsDto>, ApiError> {
    let view = state.services.list_notifications(principal).await?;
    Ok(Json(to_notifications_dto(view, state.services.now(), &tz)))
}

/// Acknowledges one of the caller's notifications and returns the list, as `GET /me/notifications` does. One already
/// acknowledged stays as it is.
#[utoipa::path(post, path = "/me/notifications/{notification}/acknowledge", tag = "me",
    security(("session" = [])), params(NotificationParams, TimeZoneHeader),
    responses(
        (status = 200, body = NotificationsDto),
        (status = 401, description = "`unauthenticated`", body = Problem),
        (status = 403, description = "`csrf_header_missing`", body = Problem),
        (status = 404, description = "`not_found`: no such notification of the caller's", body = Problem),
    ))]
async fn acknowledge_notification(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ClientTimeZone(tz): ClientTimeZone,
    ApiPath(NotificationParams { notification }): ApiPath<NotificationParams>,
) -> Result<Json<NotificationsDto>, ApiError> {
    let view = state
        .services
        .acknowledge_notification(principal, NotificationId::from_uuid(notification))
        .await?;
    Ok(Json(to_notifications_dto(view, state.services.now(), &tz)))
}

/// Acknowledges all the caller's notifications and returns the list, as `GET /me/notifications` does.
#[utoipa::path(post, path = "/me/notifications/acknowledge", tag = "me", security(("session" = [])),
    params(TimeZoneHeader),
    responses(
        (status = 200, body = NotificationsDto),
        (status = 401, description = "`unauthenticated`", body = Problem),
        (status = 403, description = "`csrf_header_missing`", body = Problem),
    ))]
async fn acknowledge_all_notifications(
    State(state): State<AppState>,
    CurrentUser(principal): CurrentUser,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<NotificationsDto>, ApiError> {
    let view = state.services.acknowledge_all_notifications(principal).await?;
    Ok(Json(to_notifications_dto(view, state.services.now(), &tz)))
}
