//! Phase 6 M6.3 (`3.2`): the embedded same-origin Web UI is served by the REMOTE router only,
//! with the locked P5 headers, and never shadows the `/v1` API or the local IPC surface.

#![cfg(feature = "web-ui")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::case_sensitive_file_extension_comparisons,
    clippy::assert_is_empty
)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use common::MockDaemon;
use dm_ipc::remote::cidr::Cidr;
use dm_ipc::remote::config::RemoteConfig;
use dm_ipc::remote::web_ui::{ASSETS, MAX_EMBEDDED_BYTES, WEB_UI_CSP, embedded_bytes};
use dm_ipc::remote::{RemoteListener, RemoteState, serve_remote};
use dm_ipc::{BearerToken, DaemonService, IpcClient, IpcEndpoint, serve_ipc};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

/// Independent copy of the locked policy (design P5): the test fails if the constant drifts.
const LOCKED_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

struct Resp {
    status: u16,
    head: String,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<String> {
        self.head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case(name)
                .then(|| v.trim().to_owned())
        })
    }
}

async fn request(addr: SocketAddr, method: &str, path: &str) -> Resp {
    let mut s = TcpStream::connect(addr).await.expect("connect");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nX-Forwarded-Proto: https\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut raw)).await;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map_or(raw.len(), |p| p + 4);
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let status = head
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Resp {
        status,
        head,
        body: raw[split..].to_vec(),
    }
}

struct Stack {
    addr: SocketAddr,
    shutdown: CancellationToken,
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn start() -> Stack {
    start_at(None).await
}

async fn start_at(base_path: Option<&str>) -> Stack {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = RemoteConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        tls: false,
        insecure: false,
        trust_proxy: true,
        trusted_proxy_cidrs: Cidr::loopback_defaults(),
        remote_admin: false,
        public_origin: Some("https://downdeck.example".to_owned()),
        cookie_login: true,
        dest_root: dir.path().to_path_buf(),
        base_path: base_path.map(str::to_owned),
        cookie_name: dm_ipc::remote::sessions::COOKIE_NAME.to_owned(),
    };
    let state = RemoteState::new(cfg.clone()).expect("state");
    let listener = RemoteListener::bind(cfg.listen, None, cfg.trusted_proxy_cidrs.clone())
        .await
        .expect("bind");
    let addr = listener.bound_addr();
    let shutdown = CancellationToken::new();
    let service: Arc<dyn DaemonService> = MockDaemon::new();
    tokio::spawn(serve_remote(listener, service, state, shutdown.clone()));
    // Keep the temp dir alive for the test's lifetime.
    std::mem::forget(dir);
    Stack { addr, shutdown }
}

fn assert_ui_headers(r: &Resp, cache: &str) {
    assert_eq!(
        r.header("content-security-policy").as_deref(),
        Some(LOCKED_CSP),
        "{}",
        r.head
    );
    assert_eq!(
        r.header("x-content-type-options").as_deref(),
        Some("nosniff")
    );
    assert_eq!(r.header("referrer-policy").as_deref(), Some("no-referrer"));
    assert_eq!(
        r.header("cross-origin-opener-policy").as_deref(),
        Some("same-origin")
    );
    assert_eq!(r.header("cache-control").as_deref(), Some(cache));
}

#[test]
fn the_csp_constant_is_exactly_the_locked_policy_with_no_data_images() {
    assert_eq!(WEB_UI_CSP, LOCKED_CSP);
    assert!(WEB_UI_CSP.contains("img-src 'self';"));
    for banned in ["data:", "unsafe-eval", "*", "blob:", "http:", "https:"] {
        assert!(
            !WEB_UI_CSP.contains(banned),
            "CSP must not contain {banned}"
        );
    }
    assert_eq!(
        WEB_UI_CSP.matches("unsafe-inline").count(),
        1,
        "only style-src-attr"
    );
    assert!(WEB_UI_CSP.contains("style-src-attr 'unsafe-inline'"));
}

#[test]
fn embedded_assets_fit_the_400_kb_budget_and_include_the_shell() {
    assert!(
        embedded_bytes() <= MAX_EMBEDDED_BYTES,
        "{} B embedded",
        embedded_bytes()
    );
    assert!(ASSETS.iter().any(|a| a.path == "/index.html"));
    assert!(
        ASSETS
            .iter()
            .any(|a| a.path.starts_with("/assets/") && a.path.ends_with(".js"))
    );
    assert!(
        ASSETS
            .iter()
            .any(|a| a.path.starts_with("/assets/") && a.path.ends_with(".css"))
    );
    // The licences ask that their text ships with the font and the icons.
    for notice in ["/licenses/Manrope-OFL.txt", "/licenses/Feather-MIT.txt"] {
        assert!(ASSETS.iter().any(|a| a.path == notice), "{notice}");
    }
}

#[tokio::test]
async fn shell_and_assets_are_served_with_the_locked_headers() {
    let stack = start().await;
    for path in ["/", "/index.html"] {
        let r = request(stack.addr, "GET", path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.head);
        assert_ui_headers(&r, "no-store");
        assert_eq!(
            r.header("content-type").as_deref(),
            Some("text/html; charset=utf-8")
        );
        let body = String::from_utf8_lossy(&r.body);
        assert!(body.contains("<div id=\"app\">"), "{body}");
    }
    // Hashed assets are immutable; the favicon is not.
    for asset in ASSETS.iter().filter(|a| a.path.starts_with("/assets/")) {
        let r = request(stack.addr, "GET", asset.path).await;
        assert_eq!(r.status, 200, "{}", asset.path);
        assert_ui_headers(&r, "public, max-age=31536000, immutable");
        assert_eq!(
            r.body, asset.bytes,
            "{} must be served byte-for-byte",
            asset.path
        );
        assert_eq!(
            r.header("content-type").as_deref(),
            Some(asset.content_type)
        );
    }
    if let Some(fav) = ASSETS.iter().find(|a| a.path == "/favicon.svg") {
        let r = request(stack.addr, "GET", fav.path).await;
        assert_eq!(r.status, 200);
        assert_ui_headers(&r, "no-store");
    }
    // HEAD carries the headers and no body.
    let head = request(stack.addr, "HEAD", "/").await;
    assert_eq!(head.status, 200);
    assert!(head.body.is_empty());
    assert_ui_headers(&head, "no-store");
}

/// Task 4.3: what an installable page needs, with types that browsers accept.
#[tokio::test]
async fn manifest_and_icons_are_served_as_such() {
    let stack = start().await;
    for (path, content_type) in [
        ("/manifest.webmanifest", "application/manifest+json"),
        ("/icon-192.png", "image/png"),
        ("/icon-512.png", "image/png"),
    ] {
        let r = request(stack.addr, "GET", path).await;
        assert_eq!(r.status, 200, "{path}");
        assert_ui_headers(&r, "no-store");
        assert_eq!(r.header("content-type").as_deref(), Some(content_type));
    }
}

#[tokio::test]
async fn below_a_base_path_the_page_is_served_unchanged() {
    let stack = start_at(Some("/downdeck")).await;
    for asset in ASSETS {
        let r = request(stack.addr, "GET", &format!("/downdeck{}", asset.path)).await;
        assert_eq!(r.status, 200, "{}", asset.path);
        assert_eq!(r.body, asset.bytes, "{}", asset.path);
        let r = request(stack.addr, "GET", asset.path).await;
        assert_eq!(r.status, 404, "{} without the prefix", asset.path);
    }
    let shell = request(stack.addr, "GET", "/downdeck/").await;
    assert_eq!(shell.status, 200);
    assert_ui_headers(&shell, "no-store");
    // Root-relative URLs in the page would leave the base path.
    let html = String::from_utf8_lossy(&shell.body);
    assert!(!html.contains("=\"/"), "{html}");
    let bare = request(stack.addr, "GET", "/downdeck").await;
    assert_eq!(bare.status, 307);
    assert_eq!(bare.header("location").as_deref(), Some("/downdeck/"));
}

#[tokio::test]
async fn path_traversal_and_unknown_paths_are_never_served() {
    let stack = start().await;
    for path in [
        "/assets/../../etc/passwd",
        "/assets/%2e%2e/%2e%2e/etc/passwd",
        "/assets/..%2f..%2fetc%2fpasswd",
        "/assets/..\\..\\windows\\win.ini",
        "/assets/",
        "/assets",
        "/assets/nope.js",
        "/index.html/",
        "//index.html",
        "/%69ndex.html",
        "/static/index.html",
        "/robots.txt",
        "/.env",
        "/src/main.ts",
    ] {
        let r = request(stack.addr, "GET", path).await;
        assert_eq!(
            r.status, 404,
            "{path} must be a 404, got {}: {}",
            r.status, r.head
        );
        assert!(
            r.header("content-security-policy").is_none(),
            "{path}: a miss must not look like the UI"
        );
        assert!(
            !String::from_utf8_lossy(&r.body).contains("root:"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn the_ui_never_shadows_the_api_and_non_read_methods_are_not_served() {
    let stack = start().await;
    // The API is untouched: anonymous -> 401 JSON, unknown -> 404 JSON, vault read -> 405.
    let health = request(stack.addr, "GET", "/v1/health").await;
    assert_eq!(health.status, 401);
    assert!(health.header("content-security-policy").is_none());
    assert_eq!(health.header("cache-control").as_deref(), Some("no-store"));
    assert!(String::from_utf8_lossy(&health.body).contains("UNAUTHORIZED"));
    let unknown = request(stack.addr, "GET", "/v1/definitely-not-a-route").await;
    assert_eq!(unknown.status, 404);
    assert!(String::from_utf8_lossy(&unknown.body).contains("error"));
    // Credentials in the URL are a 400 even where the Web UI would otherwise answer.
    for path in [
        "/?token=abc",
        "/index.html?key=abc",
        "/assets/x.js?api_key=abc",
    ] {
        let r = request(stack.addr, "GET", path).await;
        assert_eq!(r.status, 400, "{path}");
        assert!(r.header("content-security-policy").is_none(), "{path}");
    }
    // Only GET/HEAD reach the embedded table.
    for method in ["POST", "PUT", "DELETE"] {
        let r = request(stack.addr, method, "/").await;
        assert_ne!(r.status, 200, "{method} /");
        assert!(r.header("content-security-policy").is_none());
    }
}

#[tokio::test]
async fn local_ipc_never_serves_the_web_ui() {
    let dir = tempfile::tempdir().expect("tempdir");
    let dirs = dm_platform::resolve_app_dirs(Some(dir.path()), None).expect("dirs");
    let endpoint = IpcEndpoint::from_app_dirs(&dirs).expect("endpoint");
    let token = BearerToken::generate().expect("token");
    let shutdown = CancellationToken::new();
    let service: Arc<dyn DaemonService> = MockDaemon::new();
    tokio::spawn(serve_ipc(
        endpoint.clone(),
        token.clone(),
        service,
        shutdown.clone(),
    ));
    let local = IpcClient::new(endpoint, token.expose_secret());
    let mut status = None;
    for _ in 0..100 {
        if let Ok((st, body)) = local
            .raw_request(http::Method::GET, "/", bytes::Bytes::new())
            .await
        {
            status = Some((st.as_u16(), body));
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    shutdown.cancel();
    let (st, body) = status.expect("local IPC answers");
    assert_eq!(st, 404, "local IPC must not serve `/`");
    assert!(!String::from_utf8_lossy(&body).contains("<div id=\"app\">"));
}
