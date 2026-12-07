//! Asking for a password reset link by mail, opening a link and setting a password through it, by the link's token.
//! The operator makes links with a server command (accounts.md, Resetting a password).

use api_types::auth::{
    PasswordResetAccountDto, PasswordResetDto, PasswordResetOptionsDto, PasswordResetStateDto, RequestPasswordResetDto,
    SetPasswordRequestDto,
};
use api_types::me::UserDto;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::Response;
use domain::password_reset::{ResetLinkState, ResetToken};
use serde::Deserialize;
use service::ServiceError;
use service::password_reset::ResetLinkView;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::auth::signed_in_with;
use crate::error::Problem;
use crate::extract::{ApiJson, ApiPath};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(password_reset_options, request_password_reset))
        .routes(routes!(open_password_reset))
        .routes(routes!(reset_password))
}

/// `{token}`, for documenting the path as well as reading it.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
pub(crate) struct ResetTokenParams {
    /// The reset link's secret: the last part of the link, `{origin}/reset/{token}`.
    token: String,
}

/// The token in the path. One that can't be a token names nothing, so it is `404` without reading the database.
fn parse_token(params: ResetTokenParams) -> Result<ResetToken, ServiceError> {
    ResetToken::parse(&params.token).ok_or(ServiceError::NotFound)
}

fn to_password_reset_dto(view: ResetLinkView) -> PasswordResetDto {
    let account = (view.state == ResetLinkState::Working).then(|| PasswordResetAccountDto {
        display_name: view.user.display_name.as_str().to_owned(),
        username: view.user.username.to_string(),
    });
    PasswordResetDto {
        state: PasswordResetStateDto::from(view.state),
        account,
    }
}

/// Whether this server mails reset links, so the sign-in page knows whether to offer asking for one, and who to ask
/// otherwise, if the operator said. No sign-in is needed, and a session cookie or bearer token is ignored.
#[utoipa::path(get, path = "/password-resets", tag = "auth",
    responses((status = 200, description = "Whether reset links are mailed", body = PasswordResetOptionsDto)))]
async fn password_reset_options(State(state): State<AppState>) -> Json<PasswordResetOptionsDto> {
    Json(PasswordResetOptionsDto {
        by_mail: state.services.has_mail(),
        operator_contact: state.services.operator_contact().map(str::to_owned),
    })
}

/// Asks for a reset link by email address, to be mailed. Answers `202` with no body whether or not an account has
/// the address, so it reveals nothing about accounts; the mail is sent after the answer. A newer link cancels an
/// earlier one, an operator's included.
///
/// Requests are counted per address, five in 15 minutes, apart from sign-in attempts: asking never uses up the
/// address's sign-in attempts, and the reverse. The count is never cleared; it runs out with its window. No sign-in
/// is needed, and a session cookie or bearer token is ignored.
#[utoipa::path(post, path = "/password-resets", tag = "auth", request_body = RequestPasswordResetDto,
    responses(
        (status = 202, description = "Accepted; if an account has the address and doesn't sign in through the sign-in provider, a link is on its way"),
        (status = 403, description = "`csrf_header_missing`, or `password_sign_in_off`", body = Problem),
        (status = 404, description = "`not_found`: the server has no mail set up", body = Problem),
        (status = 422, description = "`email_invalid` (`field` `email`)", body = Problem),
        (status = 429, description = "`too_many_attempts`, with a `Retry-After` header in seconds", body = Problem),
    ))]
async fn request_password_reset(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<RequestPasswordResetDto>,
) -> Result<StatusCode, ApiError> {
    state.services.request_password_reset(&body.email).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Opens a reset link: whether it works, was used, was cancelled or has ended, and while it works, whose account it is
/// for. Anyone holding the token may; no sign-in is needed, and a session cookie or bearer token is ignored. A link is
/// cancelled when a newer one is made for the account, or when its password is changed while the link works.
#[utoipa::path(get, path = "/password-resets/{token}", tag = "auth",
    params(ResetTokenParams),
    responses(
        (status = 200, description = "The link, in whatever state it is in", body = PasswordResetDto),
        (status = 404, description = "No such link", body = Problem),
    ))]
async fn open_password_reset(
    State(state): State<AppState>,
    path: ApiPath<ResetTokenParams>,
) -> Result<Json<PasswordResetDto>, ApiError> {
    let token = parse_token(path.0)?;
    let view = state.services.open_password_reset(&token).await?;
    Ok(Json(to_password_reset_dto(view)))
}

/// Sets a new password for the link's account, and signs this browser in as it. The link works for 60 minutes after
/// the operator made it, and once: it is used up by this call.
///
/// Setting the password ends every sign-in of the account: its web sessions, in this browser or any other, and its
/// clients such as the command line and its personal tokens, which stop working at once. Then this browser gets a new session, in the
/// cookie of the answer, which replaces any session cookie it had, even another account's. The new password may equal
/// the old one. The account's sign-in attempts start over.
///
/// The link is checked first, then the password: a link that doesn't work answers `409` whatever the password, and a
/// password that is refused leaves the link working. Not rate limited, as a token can't be guessed.
#[utoipa::path(post, path = "/password-resets/{token}", tag = "auth",
    params(ResetTokenParams), request_body = SetPasswordRequestDto,
    responses(
        (status = 200, description = "Set; the answer is the account, and it sets the session cookie", body = UserDto),
        (status = 403, description = "`csrf_header_missing`, or `password_sign_in_off`", body = Problem),
        (status = 404, description = "No such link", body = Problem),
        (status = 409, description = "`reset_link_used`, `reset_link_cancelled` or `reset_link_ended`; `account_provider_managed`: the account signs in through the sign-in provider and can't have a password", body = Problem),
        (status = 422, description = "`field_empty`, `password_too_short` or `password_too_long` (`field` `password`). The link keeps working", body = Problem),
    ))]
async fn reset_password(
    State(state): State<AppState>,
    path: ApiPath<ResetTokenParams>,
    ApiJson(body): ApiJson<SetPasswordRequestDto>,
) -> Result<Response, ApiError> {
    let token = parse_token(path.0)?;
    let cookies = &state.cookies;
    let grant = state.services.reset_password(&token, &body.password).await?;
    Ok(signed_in_with(
        StatusCode::OK,
        &grant,
        cookies,
        UserDto::from(&grant.user),
    ))
}
