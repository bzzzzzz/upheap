//! Publishing and reading an item's documents.

mod blocks;
mod comments;
mod diff;
mod images;

use api_types::common::UserRefDto;
use api_types::documents::{
    DocumentBlockDto, DocumentDto, DocumentListDto, DocumentVersionDto, DocumentVersionQueryDto,
    DocumentVersionSummaryDto, PublishDocumentDto,
};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use domain::Timestamp;
use domain::document::VersionNumber;
use domain::due::describe_since;
use jiff::tz::TimeZone;
use service::ServiceError;
use service::documents::{DocumentVersionView, DocumentView, VersionSummaryView};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::extract::{ApiJson, ApiQuery, ClientTimeZone, TimeZoneHeader};
use crate::paths::{DocumentParams, DocumentPath, ItemParams, ItemPath};
use crate::{ApiError, AppState};

pub(crate) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(publish_document, list_documents))
        .routes(routes!(publish_document_version))
        .routes(routes!(read_document))
        .merge(blocks::routes())
        .merge(comments::routes())
        .merge(diff::routes())
        .merge(images::routes())
}

/// Publishes the item's next document as its version 1, on an open or a closed item. Documents and versions are never
/// changed or deleted, so publishing needs no `If-Match` and the item's `version` doesn't change.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/documents", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader), request_body = PublishDocumentDto,
    responses(
        (status = 201, body = DocumentVersionDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived`, `too_many_documents` (the item has 50), or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
        (status = 422, description = "A blank or too long `title`, a `source` that is blank or over 1 MB (`field_too_long`), or one with more distinct `image:` addresses than the server takes (`too_many_images`), or with an `image:` address the item has no image for (`missing_image`, its title naming each), or with more than 2,000 blocks (`too_many_blocks`), or an `html` block over 256 KB (`html_too_large`) (`field` `source`)", body = Problem),
    ))]
async fn publish_document(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<PublishDocumentDto>,
) -> Result<(StatusCode, Json<DocumentVersionDto>), ApiError> {
    let new = body.to_new_version().map_err(ServiceError::from)?;
    let view = state
        .services
        .publish_document(path.principal, path.item_id, new)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(to_version_dto(view, state.services.now(), &tz)),
    ))
}

/// Publishes the next version of a document. `{document}` is the document's number.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/versions", tag = "items", security(("session" = [])),
    params(DocumentParams, TimeZoneHeader), request_body = PublishDocumentDto,
    responses(
        (status = 201, body = DocumentVersionDto),
        (status = 400, description = "`invalid_body`, such as an unknown field", body = Problem),
        (status = 404, description = "No such item or document", body = Problem),
        (status = 409, description = "`heap_archived`, `too_many_versions` (the document has 500), or `item_held` (an agent another person sent it to has the item; the title says whose; take it back first)", body = Problem),
        (status = 422, description = "A blank or too long `title`, a `source` that is blank or over 1 MB (`field_too_long`), or one with more distinct `image:` addresses than the server takes (`too_many_images`), or with an `image:` address the item has no image for (`missing_image`, its title naming each), or with more than 2,000 blocks (`too_many_blocks`), or an `html` block over 256 KB (`html_too_large`) (`field` `source`)", body = Problem),
    ))]
async fn publish_document_version(
    State(state): State<AppState>,
    path: DocumentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiJson(body): ApiJson<PublishDocumentDto>,
) -> Result<(StatusCode, Json<DocumentVersionDto>), ApiError> {
    let new = body.to_new_version().map_err(ServiceError::from)?;
    let view = state
        .services
        .publish_document_version(path.principal, path.item_id, path.number, new)
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(to_version_dto(view, state.services.now(), &tz)),
    ))
}

/// The item's documents in number order, each with a summary of every version.
///
/// Size assumption: an item has a few documents and a document a few dozen versions, so this returns every
/// document with every version summary, without paging. Revisit if an item ever carries hundreds.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/documents", tag = "items", security(("session" = [])),
    params(ItemParams, TimeZoneHeader),
    responses((status = 200, body = DocumentListDto), (status = 404, body = Problem)))]
async fn list_documents(
    State(state): State<AppState>,
    path: ItemPath,
    ClientTimeZone(tz): ClientTimeZone,
) -> Result<Json<DocumentListDto>, ApiError> {
    let documents = state.services.list_documents(path.principal, path.item_id).await?;
    let as_of = state.services.now();
    Ok(Json(DocumentListDto {
        documents: documents
            .into_iter()
            .map(|document| to_document_dto(document, as_of, &tz))
            .collect(),
    }))
}

/// A version of a document in full: its source and its blocks. `{document}` is the document's number. The latest
/// version when `version` is left out.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}", tag = "items", security(("session" = [])),
    params(DocumentParams, DocumentVersionQueryDto, TimeZoneHeader),
    responses(
        (status = 200, body = DocumentVersionDto),
        (status = 400, description = "A `version` that isn't a positive integer", body = Problem),
        (status = 404, description = "No such item, document or version", body = Problem),
    ))]
async fn read_document(
    State(state): State<AppState>,
    path: DocumentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiQuery(query): ApiQuery<DocumentVersionQueryDto>,
) -> Result<Json<DocumentVersionDto>, ApiError> {
    let version = query.version.map(VersionNumber::from);
    let view = state
        .services
        .read_document_version(path.principal, path.item_id, path.number, version)
        .await?;
    Ok(Json(to_version_dto(view, state.services.now(), &tz)))
}

pub(crate) fn to_document_dto(view: DocumentView, as_of: Timestamp, tz: &TimeZone) -> DocumentDto {
    DocumentDto {
        number: view.document.number.get(),
        comments: view.comments,
        new_comments: view.new_comments,
        versions: view
            .versions
            .into_iter()
            .map(|summary| to_summary_dto(summary, as_of, tz))
            .collect(),
    }
}

pub(super) fn to_summary_dto(view: VersionSummaryView, as_of: Timestamp, tz: &TimeZone) -> DocumentVersionSummaryDto {
    let version = view.version;
    DocumentVersionSummaryDto {
        number: version.number.get(),
        title: version.title.as_str().to_owned(),
        created_by: view.created_by.as_ref().map(UserRefDto::from),
        created_at: version.created_at.as_millis(),
        created_label: describe_since(version.created_at, as_of, tz),
        run_id: version.run_id.map(|id| *id.as_uuid()),
    }
}

fn to_version_dto(view: DocumentVersionView, as_of: Timestamp, tz: &TimeZone) -> DocumentVersionDto {
    let version = to_summary_dto(view.version, as_of, tz);
    DocumentVersionDto {
        document: to_document_dto(view.document, as_of, tz),
        number: version.number,
        title: version.title,
        source: view.source,
        created_by: version.created_by,
        created_at: version.created_at,
        created_label: version.created_label,
        run_id: version.run_id,
        blocks: view
            .blocks
            .into_iter()
            .map(|block| DocumentBlockDto {
                key: block.block.key.to_string(),
                kind: block.block.kind.into(),
                text: block.text,
            })
            .collect(),
        last_reviewed: view.last_reviewed.map(VersionNumber::get),
    }
}
