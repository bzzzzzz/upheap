//! The web app, embedded at build time from `web/dist`. Unknown paths get `index.html`, so client-side routes
//! survive a reload.
//!
//! No page of the app may be shown in a frame on another site. Otherwise a page could frame the consent page that
//! connects the CLI, `/oauth/authorize`, under something that gets the user to click Allow (RFC 6749 §10.13). Every
//! response here says so, both the old way and the new: `X-Frame-Options` and CSP `frame-ancestors`.
//!
//! The app frames only its own addresses (`frame-src 'self'`): the HTML blocks of documents, which can't stop a frame
//! from navigating itself to another site, and so the page showing it does.
//!
//! The rest of the policy lets the app load only from its own origin. What isn't `'self'` is the hash of the inline
//! theme script in `index.html` (computed from the embedded file, so it always matches), inline styles (the `<style>`
//! elements CodeMirror injects; styles React sets through the CSSOM need no allowance) and `data:` images (Mermaid
//! diagrams are shown as `data:image/svg+xml` images).
//!
//! Mermaid draws in a frame of its own, `/mermaid-frame.html`, which the app shows hidden and sandboxed. That page has
//! its own policy: an opaque origin, no network but its own scripts, inline styles (what Mermaid sets while drawing)
//! and `data:` images, and only the app may frame it. Its module scripts are fetched with CORS from that opaque
//! origin, so everything under `/assets/` is sent with `Access-Control-Allow-Origin: *`. Those files are public build
//! output, and a request for them from the frame carries no credentials.
//!
//! No page sends a `Referer`. The reset, confirmation, email-change and invite pages carry their token in the path,
//! and the browser's default policy would put that path in the `Referer` of every request the page makes, where a
//! proxy's request log keeps it. Nothing here reads `Referer`, and the CSRF check is a header of its own.

use std::sync::LazyLock;

use axum::Router;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rust_embed::Embed;
use sha2::{Digest, Sha256};
use tower_http::set_header::SetResponseHeaderLayer;

#[derive(Embed)]
#[folder = "../../web/dist"]
#[allow_missing = true]
struct WebAssets;

/// The policy every response of the web app carries. `script-src` allows the inline theme script by its hash, when
/// the binary has a web app.
static CONTENT_SECURITY_POLICY: LazyLock<String> = LazyLock::new(|| {
    let theme_script = WebAssets::get("index.html")
        .and_then(|index| theme_script_source(&String::from_utf8_lossy(&index.data)))
        .map(|source| format!(" {source}"))
        .unwrap_or_default();
    format!(
        "default-src 'self'; script-src 'self'{theme_script}; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; \
         form-action 'self'; frame-src 'self'; frame-ancestors 'none'"
    )
});

/// The CSP source for the first inline script of `html`, one whose opening tag has no attributes: `'sha256-…'` of the
/// text between the tags.
fn theme_script_source(html: &str) -> Option<String> {
    let start = html.find("<script>")? + "<script>".len();
    let text = &html[start..start + html[start..].find("</script>")?];
    Some(format!("'sha256-{}'", STANDARD.encode(Sha256::digest(text))))
}

/// The whole app: the API with the web app behind it. With `https`, every response, the API's and the app's, tells
/// browsers to use HTTPS for this host for a year.
pub fn app(api: Router, https: bool) -> Router {
    let app = api.fallback(serve);
    if https {
        app.layer(SetResponseHeaderLayer::overriding(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000"),
        ))
    } else {
        app
    }
}

/// The policy of the page Mermaid draws in. `sandbox` gives it an opaque origin, and `frame-ancestors` lets only the app
/// frame it. The page is sent only to a frame (`Sec-Fetch-Dest: iframe`), as HTML blocks are: any site could open it
/// as a tab of its own on this address and post it a diagram, and there no sandbox stops a page navigating its tab.
const MERMAID_FRAME_PAGE: &str = "/mermaid-frame.html";
const MERMAID_FRAME_CSP: &str = "sandbox allow-scripts; default-src 'none'; script-src 'self'; \
                                 style-src 'unsafe-inline'; img-src data:; frame-ancestors 'self'";

async fn serve(uri: Uri, request: HeaderMap) -> Response {
    let path = uri.path();
    if path == MERMAID_FRAME_PAGE && request.get("sec-fetch-dest").map(HeaderValue::as_bytes) != Some(b"iframe") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (frame_options, policy) = if path == MERMAID_FRAME_PAGE {
        ("SAMEORIGIN", MERMAID_FRAME_CSP)
    } else {
        ("DENY", CONTENT_SECURITY_POLICY.as_str())
    };
    let mut response = (
        [
            (header::X_FRAME_OPTIONS, frame_options),
            (header::CONTENT_SECURITY_POLICY, policy),
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        serve_file(path),
    )
        .into_response();
    if path.starts_with("/assets/") {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    }
    response
}

fn serve_file(path: &str) -> Response {
    let path = path.trim_start_matches('/');
    if let Some(file) = WebAssets::get(path).filter(|_| !path.is_empty()) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        // Vite puts a content hash in every file name under assets/, so those can be cached forever.
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return (
            [(header::CONTENT_TYPE, mime.as_ref()), (header::CACHE_CONTROL, cache)],
            file.data,
        )
            .into_response();
    }
    match WebAssets::get("index.html") {
        Some(index) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            index.data,
        )
            .into_response(),
        None => (
            StatusCode::NOT_FOUND,
            "The web app wasn't built into this binary. Run `npm run build` in web/ and rebuild.",
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use googletest::prelude::*;

    use super::*;

    #[gtest]
    #[tokio::test]
    async fn every_app_response_carries_the_policy() -> googletest::Result<()> {
        let theme_script = WebAssets::get("index.html")
            .and_then(|index| theme_script_source(&String::from_utf8_lossy(&index.data)))
            .map(|source| format!(" {source}"))
            .unwrap_or_default();
        let expected = format!(
            "default-src 'self'; script-src 'self'{theme_script}; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             font-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; \
             frame-src 'self'; frame-ancestors 'none'"
        );
        // Built or not, the app answers these with index.html or the note that it's missing.
        for path in [
            "/",
            "/oauth/authorize?client_id=upheap-cli",
            "/login",
            "/favicon.svg",
            "/reset/a-token",
            "/invite/a-token",
        ] {
            let response = serve(path.parse().or_fail()?, HeaderMap::new()).await;

            let headers = response.headers();
            expect_that!(
                headers.get(header::X_FRAME_OPTIONS).map(|v| v.as_bytes()),
                some(eq(b"DENY")),
                "{path}"
            );
            expect_that!(
                headers.get(header::CONTENT_SECURITY_POLICY).map(|v| v.as_bytes()),
                some(eq(expected.as_bytes())),
                "{path}"
            );
            // A link's token is in its page's path; the requests the page makes mustn't carry it.
            expect_that!(
                headers.get(header::REFERRER_POLICY).map(|v| v.as_bytes()),
                some(eq(b"no-referrer")),
                "{path}"
            );
        }
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn the_mermaid_frame_page_has_its_own_policy() -> googletest::Result<()> {
        let frame = HeaderMap::from_iter([(
            header::HeaderName::from_static("sec-fetch-dest"),
            HeaderValue::from_static("iframe"),
        )]);
        let response = serve("/mermaid-frame.html".parse().or_fail()?, frame).await;

        let headers = response.headers();
        expect_that!(
            headers.get(header::X_FRAME_OPTIONS).map(|v| v.as_bytes()),
            some(eq(b"SAMEORIGIN"))
        );
        expect_that!(
            headers.get(header::CONTENT_SECURITY_POLICY).map(|v| v.as_bytes()),
            some(eq(MERMAID_FRAME_CSP.as_bytes()))
        );
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn the_mermaid_frame_page_is_sent_only_to_a_frame() -> googletest::Result<()> {
        for dest in [None, Some("document")] {
            let mut request = HeaderMap::new();
            if let Some(dest) = dest {
                request.insert("sec-fetch-dest", HeaderValue::from_static(dest));
            }
            let response = serve("/mermaid-frame.html".parse().or_fail()?, request).await;

            expect_that!(response.status(), eq(StatusCode::NOT_FOUND), "{dest:?}");
        }
        Ok(())
    }

    #[gtest]
    #[tokio::test]
    async fn only_assets_may_be_read_from_another_origin() -> googletest::Result<()> {
        for (path, expected) in [("/assets/x.js", Some(&b"*"[..])), ("/", None)] {
            let response = serve(path.parse().or_fail()?, HeaderMap::new()).await;

            expect_that!(
                response
                    .headers()
                    .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                    .map(|v| v.as_bytes()),
                eq(expected),
                "{path}"
            );
        }
        Ok(())
    }

    #[gtest]
    fn the_theme_script_is_found_by_its_hash() {
        let html = r#"<head><script>window.a = 1;</script></head><body><script type="module" src="/main.js"></script>"#;

        // printf '%s' 'window.a = 1;' | openssl dgst -sha256 -binary | base64
        expect_that!(
            theme_script_source(html),
            some(eq("'sha256-ShPZs6SyOIfeOg7tsGkUC0BIIQiM/4HlSLumBwNEK6k='"))
        );
    }

    #[gtest]
    #[tokio::test]
    async fn https_adds_strict_transport_security_to_the_api_and_the_app() -> googletest::Result<()> {
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;

        for (https, expected) in [(true, Some(&b"max-age=31536000"[..])), (false, None)] {
            let api = Router::new().route("/api/v1/x", axum::routing::get(|| async { "x" }));
            for path in ["/api/v1/x", "/"] {
                let response = app(api.clone(), https)
                    .oneshot(Request::get(path).body(Body::empty()).or_fail()?)
                    .await
                    .or_fail()?;

                expect_that!(
                    response
                        .headers()
                        .get(header::STRICT_TRANSPORT_SECURITY)
                        .map(|v| v.as_bytes()),
                    eq(expected),
                    "{path} with https {https}"
                );
            }
        }
        Ok(())
    }
}
