//! What changed between two versions of a document.

use api_types::documents::{DocumentDiffDto, DocumentDiffQueryDto};
use axum::Json;
use axum::extract::State;
use domain::document::VersionNumber;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::to_summary_dto;
use crate::error::Problem;
use crate::extract::{ApiQuery, ClientTimeZone, TimeZoneHeader};
use crate::paths::{DocumentParams, DocumentPath};
use crate::{ApiError, AppState};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(diff_document))
}

/// What changed between two versions of a document, block by block. `{document}` is the document's number. `to` is the
/// latest version when left out, and `from` the version before `to`.
///
/// Blocks are matched by the hash of their text, the part of the key before a repeat's `-2`, `-3`. A block removed and one added in the same stretch between unchanged blocks are paired in
/// order as `changed`; only a changed block with text on both sides has a word diff in `words`.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/diff", tag = "items", security(("session" = [])),
    params(DocumentParams, DocumentDiffQueryDto, TimeZoneHeader),
    responses(
        (status = 200, body = DocumentDiffDto),
        (status = 400, description = "A `from` or `to` that isn't a positive integer", body = Problem),
        (status = 404, description = "No such item, document, or `from` or `to` version", body = Problem),
        (status = 422, description = "`from` isn't older than `to`, which includes the first version without a `from` (`invalid_fields`, field `from`)", body = Problem),
    ))]
async fn diff_document(
    State(state): State<AppState>,
    path: DocumentPath,
    ClientTimeZone(tz): ClientTimeZone,
    ApiQuery(query): ApiQuery<DocumentDiffQueryDto>,
) -> Result<Json<DocumentDiffDto>, ApiError> {
    let view = state
        .services
        .diff_document_versions(
            path.principal,
            path.item_id,
            path.number,
            query.from.map(VersionNumber::from),
            query.to.map(VersionNumber::from),
        )
        .await?;
    let as_of = state.services.now();
    Ok(Json(DocumentDiffDto {
        from: to_summary_dto(view.from, as_of, &tz),
        to: to_summary_dto(view.to, as_of, &tz),
        blocks: view.blocks.into_iter().map(Into::into).collect(),
    }))
}
