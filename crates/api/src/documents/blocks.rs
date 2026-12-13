//! Serving an HTML block of a document as a page of its own, for the web app to show in a sandboxed frame.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Response};
use domain::document::{BlockKind, fence_content};
use domain::html_tail::close_left_open;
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
/// or send anything (`default-src 'none'`, styles only inline, images only `data:`), and may be framed only by the web
/// app. It runs only Upheap's height script, allowed by its hash. The block's own scripts never run, because a script
/// could reach the network over WebRTC, which no CSP directive stops in any browser.
///
/// The hash is `base64(sha256(...))` of the text between `<script>` and `</script>` in `HEIGHT_SCRIPT`, and it must
/// change with that text.
const FRAME_CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'sha256-n0jVdI9k5L2FxTKhheW+jE/pgs01mU0GBstt3K3WTPk='; style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'";

/// Appended after the block's HTML, so a `<!doctype html>` page stays in standards mode: tells the page showing the
/// frame how tall the content is. `"*"` because the frame's origin is opaque and it doesn't know the app's; the
/// message carries only a height. Opened in a tab, `parent` is the window itself and the message is ignored.
///
/// The height is where the body's content ends, not `scrollHeight`: that is never less than the frame, and a page
/// whose body fills the window (`min-height: 100vh`) would grow with the frame up to its cap. The end is the lowest
/// bottom, with its margin, of the body's descendants and of the text directly in it, then the body's and the root's
/// padding and border and the body's margin. Margins are added, not collapsed, and text and inline boxes directly in
/// the body get half a line more for the line box below them (an `<svg>` sits on the baseline): a few pixels too many
/// rather than content cut off. `position: fixed` boxes are left out, since they sit on the frame and would follow it
/// down, and a box that clips its overflow counts with its own bottom only. Every box, shown or hidden, is watched for
/// resizes, so a menu that CSS shows (`:hover`, `:checked`) is measured, and the body for changes, since a body that
/// fills the window doesn't resize when its content does. A change in the body is reported only if the height moved.
///
/// The root and the body come from `Document`'s own getters, and the range from its constructor: the block's elements
/// with a `name` (`<img name="body">`) shadow `document`'s properties of that name.
const HEIGHT_SCRIPT: &str = r#"<script>(()=>{const g=p=>Object.getOwnPropertyDescriptor(Document.prototype,p).get.call(document),d=g("documentElement"),b=g("body"),px=(s,p)=>parseFloat(s[p])||0;let last;
const height=()=>{if(!b)return d.scrollHeight;const bs=getComputedStyle(b),lead=(px(bs,"lineHeight")||1.2*px(bs,"fontSize"))/2;let end=0;
const walk=p=>{for(const n of p.childNodes){
if(n.nodeType===3){if(p===b&&n.textContent.trim()){const r=new Range();r.selectNode(n);end=Math.max(end,r.getBoundingClientRect().bottom+lead);}continue;}
if(n.nodeType!==1)continue;const s=getComputedStyle(n);if(s.position==="fixed")continue;o.observe(n);if(s.display==="none")continue;
end=Math.max(end,n.getBoundingClientRect().bottom+px(s,"marginBottom")+(p===b&&s.display.startsWith("inline")?lead:0));if(s.overflowY==="visible")walk(n);}};
walk(b);const ds=getComputedStyle(d);
return Math.ceil(end+scrollY+px(bs,"paddingBottom")+px(bs,"borderBottomWidth")+px(bs,"marginBottom")+px(ds,"paddingBottom")+px(ds,"borderBottomWidth"));};
const post=always=>{const h=height();if(always||h!==last)parent.postMessage({upheapFrameHeight:h},"*");last=h;};
const o=new ResizeObserver(()=>post(true));o.observe(d);
if(b)new MutationObserver(()=>post(false)).observe(b,{childList:true,subtree:true,attributes:true,characterData:true});})();</script>"#;

/// An `html` block of a version of a document, as a page: the content of its fence, then what closes a comment, a tag or
/// a `<textarea>` it leaves open, so the script after it isn't read as text, then a script that reports the page's
/// height to the window that frames it. Its own scripts don't run, and it is in a sandbox with no origin, so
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
        (status = 200, description = "The block's HTML, with `Content-Security-Policy` with `sandbox allow-scripts`, `default-src 'none'`, a `script-src` that allows only the page's own height script by its hash, inline styles, `data:` images and `frame-ancestors 'self'`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer` and `Cache-Control: private, no-cache`",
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
    let html = fence_content(&block.text);
    let closer = close_left_open(&html);
    Ok((headers, html + &closer + HEIGHT_SCRIPT).into_response())
}
