//! Comments on a document, on a block or on the whole of it, and replies in their threads.

use api_types::common::UserRefDto;
use api_types::documents::{
    AddDocumentCommentDto, AddDocumentReplyDto, DocumentCommentAddedDto, DocumentCommentDto, DocumentCommentListDto,
    DocumentCommentsQueryDto,
};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use domain::Timestamp;
use domain::document::{BlockKey, VersionNumber};
use domain::due::describe_since;
use jiff::tz::TimeZone;
use service::ServiceError;
use service::document_comments::{AddedDocumentComment, DocumentCommentView};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::extract::{ApiJson, ApiQuery, ClientTimeZone, TimeZoneHeader};
use crate::paths::{DocumentCommentParams, DocumentCommentPath, DocumentParams, DocumentPath};
use crate::{ApiError, AppState};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_document_comments, add_document_comment))
        .routes(routes!(add_document_reply))
}

/// The comments of a document, every one in number order. `{document}` is the document's number.
///
/// Size assumption: a document has at most a few hundred comments, so this returns all of them without paging.
/// Revisit if one ever carries thousands.
///
/// With `since_version`, only the threads with a comment created at or after the time that version was published.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments", tag = "items", security(("session" = [])),
    params(DocumentParams, DocumentCommentsQueryDto, TimeZoneHeader),
    responses(
        (status = 200, body = DocumentCommentListDto),
        (status = 400, description = "A `since_version` that isn't a positive integer", body = Problem),
        (status = 404, description = "No such item, document or `since_version`", body = Problem),
    ))]
async fn list_document_comments(
    State(state): State<AppState>,
    path: DocumentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiQuery(query): ApiQuery<DocumentCommentsQueryDto>,
) -> Result<Json<DocumentCommentListDto>, ApiError> {
    let views = state
        .services
        .list_document_comments(
            path.principal,
            path.item_id,
            path.number,
            query.since_version.map(VersionNumber::from),
        )
        .await?;
    Ok(Json(to_list_dto(views, state.services.now(), &tz)))
}

/// Adds a comment on a document, on a block of one of its versions or on the whole document, and answers with the new
/// comment's `number` and every comment of the document. Comments are never changed or
/// deleted, and adding one needs no `If-Match`; neither the item's `version` nor the document changes.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments", tag = "items", security(("session" = [])),
    params(DocumentParams, TimeZoneHeader), request_body = AddDocumentCommentDto,
    responses(
        (status = 201, body = DocumentCommentAddedDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, description = "No such item or document", body = Problem),
        (status = 409, description = "`heap_archived`, or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
        (status = 422, description = "A blank or too long `body`, a `version` the document doesn't have (`unknown_version`) or a `block` the version doesn't have (`unknown_block`)", body = Problem),
    ))]
async fn add_document_comment(
    State(state): State<AppState>,
    path: DocumentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<AddDocumentCommentDto>,
) -> Result<(StatusCode, Json<DocumentCommentAddedDto>), ApiError> {
    let text = body.to_body().map_err(ServiceError::from)?;
    let added = state
        .services
        .add_document_comment(
            path.principal,
            path.item_id,
            path.number,
            text,
            body.version.map(VersionNumber::from),
            body.block.map(BlockKey::new),
        )
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(to_added_dto(added, state.services.now(), &tz)),
    ))
}

/// Adds a reply in the thread of a comment, on the document's latest version, and answers with the new comment's
/// `number` and every comment of the document. A reply to a reply goes in the same thread: its `reply_to` is the thread's root.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/comments/{comment}/replies", tag = "items", security(("session" = [])),
    params(DocumentCommentParams, TimeZoneHeader), request_body = AddDocumentReplyDto,
    responses(
        (status = 201, body = DocumentCommentAddedDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, description = "No such item, document or comment", body = Problem),
        (status = 409, description = "`heap_archived`, or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
        (status = 422, description = "A blank or too long `body` (`field` `body`)", body = Problem),
    ))]
async fn add_document_reply(
    State(state): State<AppState>,
    path: DocumentCommentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<AddDocumentReplyDto>,
) -> Result<(StatusCode, Json<DocumentCommentAddedDto>), ApiError> {
    let text = body.to_body().map_err(ServiceError::from)?;
    let added = state
        .services
        .add_document_reply(path.principal, path.item_id, path.number, path.comment, text)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(to_added_dto(added, state.services.now(), &tz)),
    ))
}

fn to_added_dto(added: AddedDocumentComment, as_of: Timestamp, tz: &TimeZone) -> DocumentCommentAddedDto {
    DocumentCommentAddedDto {
        added: added.added.get(),
        comments: to_list_dto(added.comments, as_of, tz).comments,
    }
}

fn to_list_dto(views: Vec<DocumentCommentView>, as_of: Timestamp, tz: &TimeZone) -> DocumentCommentListDto {
    DocumentCommentListDto {
        comments: views.into_iter().map(|view| to_dto(view, as_of, tz)).collect(),
    }
}

fn to_dto(view: DocumentCommentView, as_of: Timestamp, tz: &TimeZone) -> DocumentCommentDto {
    let comment = view.comment;
    DocumentCommentDto {
        number: comment.number.get(),
        version: view.version.get(),
        block: comment.block.map(|key| key.to_string()),
        reply_to: comment.reply_to.map(|number| number.get()),
        body: comment.body.as_str().to_owned(),
        created_by: view.created_by.as_ref().map(UserRefDto::from),
        created_at: comment.created_at.as_millis(),
        created_label: describe_since(comment.created_at, as_of, tz),
        run_id: comment.run_id.map(|id| *id.as_uuid()),
        block_text: view.block_text,
    }
}
