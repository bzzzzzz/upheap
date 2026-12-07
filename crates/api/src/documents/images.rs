//! Uploading and serving the images of an item's documents.

use api_types::documents::DocumentImageDto;
use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::paths::{ImageParams, ImagePath, ItemParams, ItemPath};
use crate::{ApiError, AppState};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(upload_image))
        .routes(routes!(read_image))
}

/// Uploads an image to the item, for its documents to name as `image:<sha256>`. The body is the image's bytes; the
/// request's `Content-Type` is ignored and the type is found from the first bytes: PNG, JPEG, GIF or WebP. Uploading
/// the same bytes again changes nothing and answers the same.
#[utoipa::path(post, path = "/teams/{team}/heaps/{heap}/items/{item}/images", tag = "items", security(("session" = [])),
    params(ItemParams),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, body = DocumentImageDto),
        (status = 404, body = Problem),
        (status = 409, description = "`heap_archived`, `item_held` (an agent another person sent it to has the item; the title says whose; take it back first), `too_many_item_images` or `item_images_too_large` (the item's stored images, whether a version names them or not, are at a server limit; re-uploading an image the item has still works), or `version_conflict` (the item moved while the upload waited)", body = Problem),
        (status = 413, description = "`image_too_large`: over the server's limit", body = Problem),
        (status = 422, description = "`unsupported_image` (`field` `image`): empty, or not a PNG, JPEG, GIF or WebP image. An SVG is refused", body = Problem),
    ))]
async fn upload_image(
    State(state): State<AppState>,
    path: ItemPath,
    body: Body,
) -> Result<(StatusCode, Json<DocumentImageDto>), ApiError> {
    let limit = usize::try_from(state.services.document_limits().image_max_bytes).unwrap_or(usize::MAX);
    // One byte more than the limit, so a body over it is seen as over without reading the rest.
    let bytes = Limited::new(body, limit.saturating_add(1))
        .collect()
        .await
        .map_err(|error| match error.downcast_ref::<LengthLimitError>() {
            Some(_) => ApiError::ImageTooLarge,
            None => ApiError::BadRequest {
                code: "invalid_body",
                detail: error.to_string(),
            },
        })?
        .to_bytes();
    if bytes.len() > limit {
        return Err(ApiError::ImageTooLarge);
    }
    let (address, image_type) = state
        .services
        .upload_document_image(path.principal, path.item_id, bytes.into())
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(DocumentImageDto {
            address: address.to_string(),
            content_type: image_type.content_type().to_owned(),
        }),
    ))
}

/// An image of the item: the stored bytes, served so that nothing in them can run in the page. The bytes for an
/// address never change, so the answer is cached for a year.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/images/{sha}", tag = "items", security(("session" = [])),
    params(ImageParams),
    responses(
        (status = 200, description = "The image, with `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox` and `Cache-Control: private, max-age=31536000, immutable`",
            body = Vec<u8>, content(("image/png"), ("image/jpeg"), ("image/gif"), ("image/webp"))),
        (status = 404, description = "No such item, or the item has no image with that hash", body = Problem),
    ))]
async fn read_image(State(state): State<AppState>, path: ImagePath) -> Result<Response, ApiError> {
    let (image_type, bytes) = state
        .services
        .read_document_image(path.principal, path.item_id, &path.sha)
        .await?;
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static(image_type.content_type()),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("default-src 'none'; sandbox"),
        ),
        (
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, max-age=31536000, immutable"),
        ),
    ];
    Ok((headers, bytes).into_response())
}
