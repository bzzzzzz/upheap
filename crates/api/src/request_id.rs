//! Makes the request ID available to error responses, which only see the error.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

tokio::task_local! {
    static REQUEST_ID: String;
}

/// The current request's ID, if called while handling a request.
pub(crate) fn current_request_id() -> Option<String> {
    REQUEST_ID.try_with(Clone::clone).ok().filter(|id| !id.is_empty())
}

/// The longest `x-request-id` a client's own ID may be.
const MAX_CLIENT_ID_BYTES: usize = 64;

/// Removes the `x-request-id` header the client sent unless it is 1 to 64 ASCII letters, digits, dots, underscores or
/// hyphens, so the layer after it makes a fresh ID. The ID goes into log fields, error bodies and a response header,
/// so a client can't put its own text there.
pub(crate) async fn drop_foreign_request_id(mut request: Request) -> Request {
    let well_formed = request.headers().get("x-request-id").is_none_or(|value| {
        let bytes = value.as_bytes();
        (1..=MAX_CLIENT_ID_BYTES).contains(&bytes.len())
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    });
    if !well_formed {
        request.headers_mut().remove("x-request-id");
    }
    request
}

/// Runs the rest of the stack with the `x-request-id` header value in scope.
pub(crate) async fn scope_request_id(request: Request, next: Next) -> Response {
    let id = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    REQUEST_ID.scope(id, next.run(request)).await
}
