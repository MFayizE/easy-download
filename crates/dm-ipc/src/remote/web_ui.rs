//! Same-origin Web UI (feature `web-ui`, default OFF; implies `remote`).
//!
//! `apps/web/dist/` is embedded by `build.rs` (`include_bytes!`, no extra crate) and served ONLY by
//! the remote router, from the same origin as the API, with the locked P5 security headers.
//! Assets are looked up by exact path in a static table, so there is no filesystem access and no
//! path traversal surface; `/v1/*` is never intercepted and local IPC never serves any of this.

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;

/// The one locked Content-Security-Policy (design P5): `img-src 'self'` (no `data:`; icons are
/// inline SVG), inline styles only through `style-src-attr`. Mirrored by `check-web-security.mjs`
/// rule `W-8`, which fails the build when the two drift.
pub const WEB_UI_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

/// Total embedded size budget (`apps/web` assets).
pub const MAX_EMBEDDED_BYTES: usize = 400_000;

/// One embedded file.
pub struct Asset {
    pub path: &'static str,
    pub content_type: &'static str,
    pub bytes: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

const CROSS_ORIGIN_OPENER_POLICY: HeaderName =
    HeaderName::from_static("cross-origin-opener-policy");
const CONTENT_SECURITY_POLICY: HeaderName = HeaderName::from_static("content-security-policy");
const IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// Looks an embedded asset up by its exact URL path (`/` is the shell).
#[must_use]
pub fn lookup(path: &str) -> Option<&'static Asset> {
    let wanted = if path == "/" { "/index.html" } else { path };
    ASSETS.iter().find(|a| a.path == wanted)
}

/// Serves the Web UI for `GET`/`HEAD` of an embedded path; `None` for everything else, which then
/// continues through the normal (authenticated, deny-by-default) pipeline.
#[must_use]
pub fn serve(method: &Method, path: &str) -> Option<Response> {
    if method != Method::GET && method != Method::HEAD {
        return None;
    }
    let asset = lookup(path)?;
    let hashed = asset.path.starts_with("/assets/");
    let mut resp = Response::new(if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(asset.bytes)
    });
    *resp.status_mut() = StatusCode::OK;
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
    h.insert(CONTENT_LENGTH, HeaderValue::from(asset.bytes.len()));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(WEB_UI_CSP),
    );
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(
        CROSS_ORIGIN_OPENER_POLICY,
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static(if hashed { IMMUTABLE } else { "no-store" }),
    );
    Some(resp)
}

/// Sum of every embedded file (budget test).
#[must_use]
pub fn embedded_bytes() -> usize {
    ASSETS.iter().map(|a| a.bytes.len()).sum()
}
