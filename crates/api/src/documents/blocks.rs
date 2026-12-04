//! Serving an HTML block of a document as a page of its own, for the web app to show in a sandboxed frame.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use domain::document::{BlockKind, fence_content};
use service::ServiceError;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::error::Problem;
use crate::paths::{DocumentBlockParams, DocumentBlockPath};
use crate::{ApiError, AppState};

pub(super) fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(read_block))
}

/// What the page says about itself: it runs in an opaque origin (`sandbox` without `allow-same-origin`), can't load
/// or send anything (`default-src 'none'`, scripts and styles only inline, images only `data:`), and may be framed
/// only by the web app.
const FRAME_CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'";

/// Appended after the block's HTML, so a `<!doctype html>` page stays in standards mode: tells the page showing the
/// frame how tall the content is. `"*"` because the frame's origin is opaque and it doesn't know the app's; the
/// message carries only a height. Opened in a tab, `parent` is the window itself and the message is ignored.
///
/// The height is where the body's content ends, not `scrollHeight`: that is never less than the frame, and a page
/// whose body fills the window (`min-height: 100vh`) would grow with the frame up to its cap. The end is the lowest
/// bottom of the body's children and text, with the last margin and the body's padding, border and margin below it
/// (margins collapse into one when the body has no padding or border). The children are watched as well as the
/// root, since a body that fills the window doesn't resize when its content does.
const HEIGHT_SCRIPT: &str = r#"<script>(()=>{const d=document.documentElement,b=document.body,px=(e,p)=>parseFloat(getComputedStyle(e)[p])||0;
const height=()=>{if(!b)return d.scrollHeight;const r=document.createRange();r.selectNodeContents(b);
const below=px(b,"paddingBottom")+px(b,"borderBottomWidth"),bm=px(b,"marginBottom");
let end=r.getBoundingClientRect().bottom+below+bm;
for(const c of b.children){const m=px(c,"marginBottom");end=Math.max(end,c.getBoundingClientRect().bottom+(below?m+below+bm:Math.max(m,bm)));}
return Math.ceil(end+scrollY);};
const o=new ResizeObserver(()=>parent.postMessage({upheapFrameHeight:height()},"*"));o.observe(d);
if(b){o.observe(b);for(const c of b.children)o.observe(c);new MutationObserver(l=>{for(const m of l)for(const n of m.addedNodes)if(n instanceof Element)o.observe(n);}).observe(b,{childList:true});}})();</script>"#;

/// An `html` block of a version of a document, as a page: the content of its fence, then a script that reports the
/// page's height to the window that frames it. It runs in a sandbox with no origin and can't reach the network, so
/// nothing in it acts as the reader. `{document}` and `{version}` are numbers, `{key}` is the block's key in that
/// version. Only a block of kind `frame` is served: no other kind is ever sent as HTML.
///
/// Only to a frame (`Sec-Fetch-Dest: iframe`): opened as the page of a tab, the block would be the top of it, and no
/// sandbox stops a page navigating its own tab, so it could send what a reader types in it to any site. In a frame,
/// the web app's `frame-src 'self'` stops that. Anything else gets a 404; the web app shows a block full width in a
/// frame of its own page.
#[utoipa::path(get, path = "/teams/{team}/heaps/{heap}/items/{item}/documents/{document}/versions/{version}/blocks/{key}", tag = "items", security(("session" = [])),
    params(DocumentBlockParams),
    responses(
        (status = 200, description = "The block's HTML, with `Content-Security-Policy: sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer` and `Cache-Control: private, no-cache`",
            body = String, content_type = "text/html"),
        (status = 404, description = "No such item, document or version, no block with that key in the version, a block that isn't an `html` block, or a request not made by a frame (`Sec-Fetch-Dest` other than `iframe`)", body = Problem),
    ))]
async fn read_block(
    State(state): State<AppState>,
    path: DocumentBlockPath,
    request: HeaderMap,
) -> Result<Response, ApiError> {
    if request.get("sec-fetch-dest").map(HeaderValue::as_bytes) != Some(b"iframe") {
        return Err(ServiceError::NotFound.into());
    }
    let view = state
        .services
        .read_document_version(path.principal, path.item_id, path.number, Some(path.version))
        .await?;
    let block = view
        .blocks
        .iter()
        .find(|block| block.block.kind == BlockKind::Frame && block.block.key.as_str() == path.key)
        .ok_or(ServiceError::NotFound)?;
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(FRAME_CSP)),
        (header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache")),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
    ];
    Ok((headers, fence_content(&block.text) + HEIGHT_SCRIPT).into_response())
}
