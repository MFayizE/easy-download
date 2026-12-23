//! Phase 6 M6.1 (`1.3`–`1.10`): the remote listener stack, exercised over real TCP.
//!
//! The listener is started with a mock [`DaemonService`] (in-memory key store) behind a plaintext
//! socket that models a TLS-terminating trusted proxy on loopback (`--trust-proxy`), so every P1
//! (auth / rate-limit / cache / sessions / CSRF), P4 (proxy trust) and route-policy behaviour is
//! tested with a minimal hand-rolled HTTP/1.1 client. TLS itself is covered by the daemon-level
//! suite (`m61_remote_security.rs`).

#![cfg(feature = "remote")]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::format_push_string
)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use dm_ipc::remote::cidr::Cidr;
use dm_ipc::remote::config::{RemoteConfig, session_cookie_name};
use dm_ipc::remote::keys::{generate_key, hash_secret, parse_key};
use dm_ipc::remote::policy::{POLICY_ROWS, RouteClass, classify};
use dm_ipc::remote::{RemoteListener, RemoteState, serve_remote};
use dm_ipc::{DaemonService, RemoteKeyRecord, local_route_decls, remote_route_decls};
use dm_protocol::v1::RemoteScope;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

const ORIGIN: &str = "https://downdeck.example";

mod common;
use common::MockDaemon;

// ---------------------------------------------------------------------------------------------
// Stack harness
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Opts {
    admin: bool,
    cookie_login: bool,
    trust_proxy: bool,
    base_path: Option<&'static str>,
    cookie_suffix: Option<&'static str>,
}

const DEFAULT_OPTS: Opts = Opts {
    admin: true,
    cookie_login: true,
    trust_proxy: true,
    base_path: None,
    cookie_suffix: None,
};

struct Stack {
    addr: SocketAddr,
    state: Arc<RemoteState>,
    svc: Arc<MockDaemon>,
    shutdown: CancellationToken,
    _dir: tempfile::TempDir,
}

impl Drop for Stack {
    fn drop(&mut self) {
        self.shutdown.cancel();
    }
}

async fn start(opts: Opts) -> Stack {
    let dir = tempfile::tempdir().expect("tempdir");
    let cfg = RemoteConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        tls: false,
        insecure: false,
        trust_proxy: opts.trust_proxy,
        trusted_proxy_cidrs: Cidr::loopback_defaults(),
        remote_admin: opts.admin,
        public_origin: opts.cookie_login.then(|| ORIGIN.to_owned()),
        cookie_login: opts.cookie_login,
        dest_root: dir.path().to_path_buf(),
        base_path: opts.base_path.map(str::to_owned),
        cookie_name: session_cookie_name(opts.cookie_suffix).unwrap(),
    };
    let state = RemoteState::new(cfg.clone()).expect("remote state");
    let listener = RemoteListener::bind(cfg.listen, None, cfg.trusted_proxy_cidrs.clone())
        .await
        .expect("bind remote listener");
    let addr = listener.bound_addr();
    let svc = MockDaemon::new();
    let shutdown = CancellationToken::new();
    let service: Arc<dyn DaemonService> = svc.clone();
    tokio::spawn(serve_remote(
        listener,
        service,
        Arc::clone(&state),
        shutdown.clone(),
    ));
    Stack {
        addr,
        state,
        svc,
        shutdown,
        _dir: dir,
    }
}

/// Mints and stores a real key; returns `(id8, full key)`.
async fn make_key(stack: &Stack, scope: RemoteScope) -> (String, String) {
    let generated = generate_key().expect("generate");
    let parsed = parse_key(&generated.full).expect("shape");
    let secret = parsed.secret.to_owned();
    let phc = tokio::task::spawn_blocking(move || hash_secret(&secret).expect("hash"))
        .await
        .expect("join");
    stack.svc.keys.lock().unwrap().insert(
        generated.id8.clone(),
        RemoteKeyRecord {
            id8: generated.id8.clone(),
            label: "test".to_owned(),
            scope,
            phc,
            created_at: 1,
            last_used_at: None,
            revoked_at: None,
        },
    );
    (generated.id8, generated.full)
}

// ---------------------------------------------------------------------------------------------
// Minimal HTTP/1.1 keep-alive client
// ---------------------------------------------------------------------------------------------

#[derive(Debug)]
struct Resp {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Resp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn all(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

struct Client {
    addr: SocketAddr,
    stream: Option<TcpStream>,
}

impl Client {
    fn new(addr: SocketAddr) -> Self {
        Self { addr, stream: None }
    }

    async fn request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Resp {
        for attempt in 0..2 {
            if self.stream.is_none() {
                self.stream = Some(TcpStream::connect(self.addr).await.expect("connect"));
            }
            match self.try_request(method, path, headers, body).await {
                Some(r) => return r,
                None if attempt == 0 => self.stream = None,
                None => break,
            }
        }
        panic!("request {method} {path} failed twice");
    }

    async fn try_request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> Option<Resp> {
        let stream = self.stream.as_mut()?;
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: downdeck.example\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        if let Some(b) = body {
            req.push_str(&format!("Content-Length: {}\r\n", b.len()));
        } else if matches!(method, "POST" | "PUT") {
            req.push_str("Content-Length: 0\r\n");
        }
        req.push_str("\r\n");
        let mut bytes = req.into_bytes();
        if let Some(b) = body {
            bytes.extend_from_slice(b);
        }
        stream.write_all(&bytes).await.ok()?;
        let resp = read_response(stream).await?;
        if resp
            .header("connection")
            .is_some_and(|v| v.eq_ignore_ascii_case("close"))
        {
            self.stream = None;
        }
        Some(resp)
    }
}

async fn read_response(stream: &mut TcpStream) -> Option<Resp> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut tmp))
            .await
            .ok()?
            .ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines.next()?.split(' ').nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines
        .filter(|l| !l.is_empty())
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        })
        .collect();
    let mut body = buf[head_end..].to_vec();
    let no_body = status == 204 || status == 304 || (100..200).contains(&status);
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok());
    let chunked = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked")
    });
    if !no_body {
        if let Some(len) = len {
            while body.len() < len {
                let n = stream.read(&mut tmp).await.ok()?;
                if n == 0 {
                    return None;
                }
                body.extend_from_slice(&tmp[..n]);
            }
            body.truncate(len);
        } else if chunked {
            // Decode chunked bodies (small JSON only).
            let mut raw = body;
            let mut out = Vec::new();
            loop {
                let Some(nl) = raw.windows(2).position(|w| w == b"\r\n") else {
                    let n = stream.read(&mut tmp).await.ok()?;
                    if n == 0 {
                        return None;
                    }
                    raw.extend_from_slice(&tmp[..n]);
                    continue;
                };
                let size =
                    usize::from_str_radix(String::from_utf8_lossy(&raw[..nl]).trim(), 16).ok()?;
                if size == 0 {
                    break;
                }
                while raw.len() < nl + 2 + size + 2 {
                    let n = stream.read(&mut tmp).await.ok()?;
                    if n == 0 {
                        return None;
                    }
                    raw.extend_from_slice(&tmp[..n]);
                }
                out.extend_from_slice(&raw[nl + 2..nl + 2 + size]);
                raw.drain(..nl + 2 + size + 2);
            }
            body = out;
        }
    }
    Some(Resp {
        status,
        headers,
        body,
    })
}

fn bearer(key: &str) -> String {
    format!("Bearer {key}")
}

fn concrete(template: &str) -> String {
    template
        .replace("{id8}", "abcd1234")
        .replace("{id}", "abc")
        .replace("{name}", "ffmpeg")
        .replace("{kind}", "hf_token")
}

async fn spin_until(secs: u64, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(secs);
    while !cond() {
        assert!(
            std::time::Instant::now() < deadline,
            "condition not met in time"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------------------------------------
// 1.8 route registry <-> policy completeness
// ---------------------------------------------------------------------------------------------

#[test]
fn every_declared_route_has_a_policy_row_and_every_row_is_declared() {
    let remote = remote_route_decls();
    let local = local_route_decls();
    for (m, t) in &remote {
        assert!(
            classify(m, t).is_some(),
            "route {m} {t} is registered but has NO remote policy row (deny-by-default breaks the build)"
        );
    }
    for (m, t) in POLICY_ROWS {
        assert!(
            remote.iter().any(|(dm, dt)| dm == m && dt == t),
            "policy row {m} {t} does not correspond to any registered route"
        );
        assert!(
            classify(m, t).is_some(),
            "POLICY_ROWS lists {m} {t} but classify() lacks it"
        );
    }
    // The auth session routes exist only on the remote router.
    assert!(!local.iter().any(|(_, t)| *t == "/v1/auth/session"));
    assert!(remote.iter().any(|(_, t)| *t == "/v1/auth/session"));
    // No vault readback exists anywhere.
    assert!(
        !remote
            .iter()
            .any(|(m, t)| *m == "GET" && t.starts_with("/v1/vault"))
    );
}

// ---------------------------------------------------------------------------------------------
// 1.8 scope x route x {admin-off, admin-on} matrix, local-only routes, vault 405
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn scope_route_matrix_matches_the_static_policy_table() {
    check_scope_route_matrix(None).await;
}

#[tokio::test]
async fn scope_route_matrix_is_the_same_below_a_base_path() {
    check_scope_route_matrix(Some("/downdeck")).await;
}

async fn check_scope_route_matrix(base_path: Option<&'static str>) {
    for admin in [false, true] {
        let stack = start(Opts {
            admin,
            base_path,
            ..DEFAULT_OPTS
        })
        .await;
        let base = base_path.unwrap_or_default();
        let (_, read) = make_key(&stack, RemoteScope::Read).await;
        let (_, control) = make_key(&stack, RemoteScope::Control).await;
        let (_, admin_key) = make_key(&stack, RemoteScope::Admin).await;
        let mut c = Client::new(stack.addr);
        let mut checked = 0usize;

        for (method, template) in remote_route_decls() {
            if template == "/v1/events" || template == "/v1/auth/session" {
                continue; // WebSocket + login/session routes have dedicated tests below.
            }
            let path = format!("{base}{}", concrete(template));
            let class = classify(method, template).expect("row");
            let body: Option<&[u8]> = matches!(method, "POST" | "PUT").then_some(b"{}".as_slice());
            let ct = [("Content-Type", "application/json")];

            // Anonymous caller.
            let anon = c.request(method, &path, &ct, body).await;
            match class {
                RouteClass::LocalOnly => {
                    assert!(
                        anon.status == 404 || anon.status == 405,
                        "{method} {template}: local-only route reachable anonymously ({})",
                        anon.status
                    );
                    assert!(
                        anon.status == 404,
                        "{method} {template}: local-only must look absent"
                    );
                }
                RouteClass::Admin if !admin => {
                    assert_eq!(anon.status, 403, "{method} {template}: admin-off");
                }
                RouteClass::Public => {}
                _ => assert_eq!(anon.status, 401, "{method} {template}: anonymous"),
            }

            for (name, key, scope) in [
                ("read", &read, RemoteScope::Read),
                ("control", &control, RemoteScope::Control),
                ("admin", &admin_key, RemoteScope::Admin),
            ] {
                let auth = bearer(key);
                let hdrs = [
                    ("Authorization", auth.as_str()),
                    ("Content-Type", "application/json"),
                ];
                let r = c.request(method, &path, &hdrs, body).await;
                let who = format!("{method} {template} with {name} key (admin={admin})");
                match class {
                    RouteClass::LocalOnly => {
                        assert_eq!(
                            r.status, 404,
                            "{who}: local-only routes never answer remotely"
                        );
                        assert_eq!(r.json()["error"]["message"], "not found", "{who}");
                    }
                    RouteClass::Admin if !admin => assert_eq!(r.status, 403, "{who}"),
                    _ => match class.required_scope() {
                        Some(req) if scope < req => assert_eq!(r.status, 403, "{who}"),
                        _ => assert!(
                            !matches!(r.status, 401 | 403),
                            "{who}: expected the request to reach the handler, got {}",
                            r.status
                        ),
                    },
                }
                checked += 1;
            }
        }
        assert!(checked >= 120, "matrix suspiciously small: {checked}");

        // `GET /v1/vault/*` has no handler anywhere: 405 over the remote listener too.
        let auth = bearer(&admin_key);
        let r = c
            .request(
                "GET",
                &format!("{base}/v1/vault/hf_token"),
                &[("Authorization", auth.as_str())],
                None,
            )
            .await;
        assert_eq!(r.status, 405, "vault readback must be 405 remotely");
    }
}

/// Task 4.1: every policy row, the event socket and the session routes included, gives the same
/// answer below a base path as without one, and nothing at all without the prefix.
#[tokio::test]
async fn all_policy_rows_answer_alike_with_and_without_a_base_path() {
    assert_eq!(POLICY_ROWS.len(), 72);
    for admin in [false, true] {
        let mut answers: Vec<Vec<(String, u16, String)>> = Vec::new();
        for base_path in [None, Some("/apps/downdeck")] {
            let stack = start(Opts {
                admin,
                base_path,
                ..DEFAULT_OPTS
            })
            .await;
            let mut callers = vec![("anonymous", String::new())];
            for (name, scope) in [
                ("read", RemoteScope::Read),
                ("control", RemoteScope::Control),
                ("admin", RemoteScope::Admin),
            ] {
                callers.push((name, bearer(&make_key(&stack, scope).await.1)));
            }
            let mut c = Client::new(stack.addr);
            let mut seen = Vec::new();
            for (method, template) in POLICY_ROWS {
                let path = concrete(template);
                for (name, auth) in &callers {
                    let mut headers = vec![("Content-Type", "application/json")];
                    if !auth.is_empty() {
                        headers.push(("Authorization", auth.as_str()));
                    }
                    let body = matches!(*method, "POST" | "PUT").then_some(b"{}".as_slice());
                    let full = format!("{}{path}", base_path.unwrap_or_default());
                    let r = c.request(method, &full, &headers, body).await;
                    seen.push((
                        format!("{method} {template} as {name}"),
                        r.status,
                        r.json()["error"]["message"].to_string(),
                    ));
                    if base_path.is_some() {
                        let r = c.request(method, &path, &headers, body).await;
                        assert_eq!(r.status, 404, "{method} {path} without the prefix");
                        assert_eq!(r.json()["error"]["message"], "not found");
                    }
                }
            }
            answers.push(seen);
        }
        assert_eq!(answers[0].len(), POLICY_ROWS.len() * 4);
        assert_eq!(answers[0], answers[1], "admin={admin}");
    }
}

/// Task 4.1: no other spelling of a path reaches a handler, even with an admin key.
#[tokio::test]
async fn path_confusion_never_gets_past_the_base_path() {
    let stack = start(Opts {
        base_path: Some("/downdeck"),
        ..DEFAULT_OPTS
    })
    .await;
    let (_, key) = make_key(&stack, RemoteScope::Admin).await;
    let auth = bearer(&key);
    let auth = [("Authorization", auth.as_str())];
    let mut c = Client::new(stack.addr);
    let ok = c
        .request("GET", "/downdeck/v1/downloads", &auth, None)
        .await;
    assert_eq!(ok.status, 200);
    for path in [
        "/downdeck/downdeck/v1/downloads",
        "/%64owndeck/v1/downloads",
        "/downdeck%2fv1/downloads",
        "/downdeck/%761/downloads",
        "/downdeck//v1/downloads",
        "//downdeck/v1/downloads",
        "/downdeck/../v1/downloads",
        "/downdeck/../downdeck/v1/downloads",
        "/downdeck/./v1/downloads",
        "/./downdeck/v1/downloads",
        "/x/../downdeck/v1/downloads",
        "/downdeck/%2e%2e/v1/downloads",
        "/downdeck;/v1/downloads",
        "/downdeck-evil/v1/downloads",
        "/downdeckx/v1/downloads",
        "/downdeckv1/downloads",
        "/DOWNDECK/v1/downloads",
        "/v1/downloads",
        "/",
        "/index.html",
        "/downdeck/unknown",
    ] {
        let r = c.request("GET", path, &auth, None).await;
        assert!(matches!(r.status, 400 | 404), "{path}: {}", r.status);
    }

    // The base path itself leads to its slash form, on this origin and without the query.
    for path in ["/downdeck", "/downdeck?next=https://evil.example"] {
        let r = c.request("GET", path, &[], None).await;
        assert_eq!(r.status, 307, "{path}");
        assert_eq!(r.header("location"), Some("/downdeck/"));
    }
    assert_eq!(
        c.request("POST", "/downdeck", &auth, None).await.status,
        404
    );
}

/// A credential in the URL gets the same refusal wherever the request points.
#[tokio::test]
async fn url_credentials_are_refused_inside_and_outside_the_base_path() {
    let stack = start(Opts {
        base_path: Some("/downdeck"),
        ..DEFAULT_OPTS
    })
    .await;
    let mut c = Client::new(stack.addr);
    for path in [
        "/downdeck",
        "/downdeck/",
        "/downdeck/v1/health",
        "/v1/health",
        "/",
        "/x",
    ] {
        for query in ["token=secret", "api_key=secret", "a=b&Session=secret"] {
            let url = format!("{path}?{query}");
            let mut stream = TcpStream::connect(stack.addr).await.unwrap();
            let head = format!("HEAD {url} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
            stream.write_all(head.as_bytes()).await.unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await.unwrap();
            assert!(answer.starts_with("HTTP/1.1 400 "), "HEAD {url}: {answer}");
            for method in ["GET", "POST"] {
                let r = c.request(method, &url, &[], None).await;
                assert_eq!(r.status, 400, "{method} {url}");
                assert!(r.text().contains("credentials must not be sent in the URL"));
                assert!(!r.text().contains("secret"));
                assert_eq!(r.header("location"), None);
                assert_eq!(r.header("cache-control"), Some("no-store"));
                assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
                assert_eq!(r.header("referrer-policy"), Some("no-referrer"));
            }
        }
    }
    assert_eq!(stack.state.argon2_runs(), 0);
}

/// Tasks 4.1 and 4.2: sign-in, CSRF and the event socket below a base path.
#[tokio::test]
async fn cookie_login_and_events_work_below_a_base_path() {
    let stack = start(Opts {
        base_path: Some("/downdeck"),
        ..DEFAULT_OPTS
    })
    .await;
    let (_, key) = make_key(&stack, RemoteScope::Control).await;
    let mut c = Client::new(stack.addr);
    let headers = login_headers(ORIGIN);
    let headers: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let body = serde_json::json!({ "key": key }).to_string();
    let r = c
        .request(
            "POST",
            "/downdeck/v1/auth/session",
            &headers,
            Some(body.as_bytes()),
        )
        .await;
    assert_eq!(r.status, 200);
    // `__Host-` cookies must have `Path=/`: browsers reject any other path.
    let cookie = cookie_of(&r);
    assert_eq!(
        r.all("set-cookie"),
        [format!(
            "{cookie}; HttpOnly; Secure; SameSite=Strict; Path=/"
        )]
    );
    assert!(cookie.starts_with("__Host-downdeck_session="));
    let csrf = r.json()["csrf"].as_str().expect("csrf").to_owned();

    let pause = "/downdeck/v1/downloads/pause-all";
    let session = [("Cookie", cookie.as_str()), ("Origin", ORIGIN)];
    let r = c.request("POST", pause, &session, None).await;
    assert_eq!(r.status, 403, "no CSRF value");
    let with_csrf = [session[0], session[1], ("X-Downdeck-CSRF", csrf.as_str())];
    let r = c.request("POST", pause, &with_csrf, None).await;
    assert_eq!(r.status, 200);

    let (st, _open) = ws_upgrade_at(stack.addr, "/downdeck/v1/events", &session).await;
    assert_eq!(st, 101);
    let foreign = [session[0], ("Origin", "https://evil.example")];
    let (st, _) = ws_upgrade_at(stack.addr, "/downdeck/v1/events", &foreign).await;
    assert_eq!(st, 403);
    let (st, _) = ws_upgrade(stack.addr, &session).await;
    assert_eq!(st, 404, "without the prefix");
}

/// Task 4.2: cookies are shared by every port of a host, so two daemons need different names.
#[tokio::test]
async fn two_daemons_on_one_host_keep_their_sessions_apart() {
    let daemon = |cookie_suffix| {
        start(Opts {
            cookie_suffix,
            ..DEFAULT_OPTS
        })
    };
    let (a, b) = (daemon(Some("nas-1")).await, daemon(Some("nas-2")).await);
    let (_, key_a) = make_key(&a, RemoteScope::Control).await;
    let (_, key_b) = make_key(&b, RemoteScope::Read).await;
    let (mut to_a, mut to_b) = (Client::new(a.addr), Client::new(b.addr));
    let in_a = login(&mut to_a, &key_a, &[]).await;
    let cookie_a = cookie_of(&in_a);
    // The browser already sends the first daemon's cookie to the second one.
    let in_b = login(&mut to_b, &key_b, &[("Cookie", cookie_a.as_str())]).await;
    let cookie_b = cookie_of(&in_b);
    assert!(cookie_a.starts_with("__Host-downdeck_session_nas-1="));
    assert!(cookie_b.starts_with("__Host-downdeck_session_nas-2="));
    for (r, cookie) in [(&in_a, &cookie_a), (&in_b, &cookie_b)] {
        assert_eq!(
            r.all("set-cookie"),
            [format!(
                "{cookie}; HttpOnly; Secure; SameSite=Strict; Path=/"
            )]
        );
    }

    let info = "/v1/auth/session";
    let jar = format!("{cookie_a}; {cookie_b}");
    let both = [("Cookie", jar.as_str())];
    let r = to_a.request("GET", info, &both, None).await;
    assert_eq!(r.json()["scope"], "control");
    let r = to_b.request("GET", info, &both, None).await;
    assert_eq!(r.json()["scope"], "read");
    // The other daemon's cookie alone is no credential.
    let only_b = [("Cookie", cookie_b.as_str())];
    assert_eq!(to_a.request("GET", info, &only_b, None).await.status, 401);

    // Signing out of one leaves the other signed in.
    let csrf = in_a.json()["csrf"].as_str().expect("csrf").to_owned();
    let out = [
        both[0],
        ("Origin", ORIGIN),
        ("X-Downdeck-CSRF", csrf.as_str()),
    ];
    let r = to_a.request("DELETE", info, &out, None).await;
    assert_eq!(r.status, 204);
    assert_eq!(
        r.all("set-cookie"),
        ["__Host-downdeck_session_nas-1=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0"]
    );
    assert_eq!(to_a.request("GET", info, &both, None).await.status, 401);
    assert_eq!(to_b.request("GET", info, &both, None).await.status, 200);
}

// ---------------------------------------------------------------------------------------------
// P1: size gate, URL secrets, local token, per-IP lockout, timing classes
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn oversized_malformed_and_url_credentials_never_reach_argon2() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;
    let mut c = Client::new(stack.addr);
    let base = stack.state.argon2_runs();

    // > 256-byte credential: rejected before any parsing or hashing.
    let long = format!("Bearer ddk_{}", "A".repeat(300));
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", long.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 401);
    // Wrong shape / wrong scheme.
    for h in ["Bearer nonsense", "Basic abc", "bearer ddk_x", "Bearer "] {
        let r = c
            .request("GET", "/v1/health", &[("Authorization", h)], None)
            .await;
        assert_eq!(r.status, 401, "{h}");
    }
    assert_eq!(
        stack.state.argon2_runs(),
        base,
        "none of these may cost an Argon2 run"
    );

    // Credentials in the URL: 400, never echoed.
    for q in [
        "/v1/health?token=SECRETVALUE",
        "/v1/health?key=SECRETVALUE",
        "/v1/downloads?access_token=SECRETVALUE",
    ] {
        let auth = bearer(&key);
        let r = c
            .request("GET", q, &[("Authorization", auth.as_str())], None)
            .await;
        assert_eq!(r.status, 400, "{q}");
        assert!(!r.text().contains("SECRETVALUE"), "{q}: secret echoed back");
    }

    // The local IPC file token is meaningless remotely.
    let local = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let auth = bearer(local);
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 401);

    // Uniform error envelope for every failure.
    assert_eq!(r.json()["error"]["code"], "UNAUTHORIZED");
}

#[tokio::test]
async fn ten_thousand_guesses_lock_out_the_ip_and_bypass_argon2() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, good) = make_key(&stack, RemoteScope::Read).await;
    let mut c = Client::new(stack.addr);

    let mut ok401 = 0u32;
    let mut locked = 0u32;
    let mut retry_after_seen = false;
    for _ in 0..10_000u32 {
        // Well-formed keys with unknown ids: each costs one (dummy) Argon2 run until locked out.
        let guess = generate_key().expect("guess").full;
        let auth = bearer(&guess);
        let r = c
            .request(
                "GET",
                "/v1/health",
                &[("Authorization", auth.as_str())],
                None,
            )
            .await;
        match r.status {
            401 => ok401 += 1,
            429 => {
                locked += 1;
                let ra: u64 = r
                    .header("retry-after")
                    .expect("Retry-After on 429")
                    .parse()
                    .expect("secs");
                assert!((1..=900).contains(&ra), "Retry-After {ra}");
                retry_after_seen = true;
            }
            other => panic!("unexpected status {other}"),
        }
    }
    assert!(retry_after_seen);
    assert!(
        ok401 <= 11,
        "only the burst may be answered with 401, got {ok401}"
    );
    assert!(
        locked >= 9_989,
        "lockout must cover the rest of the run, got {locked}"
    );
    assert!(
        stack.state.argon2_runs() <= 11,
        "Argon2 must be bypassed while locked: {} runs for 10000 attempts",
        stack.state.argon2_runs()
    );

    // Even the legitimate key is refused from the locked-out address, still without hashing.
    let runs = stack.state.argon2_runs();
    let auth = bearer(&good);
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 429);
    assert_eq!(stack.state.argon2_runs(), runs);

    // A different client behind the trusted proxy is unaffected.
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "203.0.113.9"),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 200, "lockout is per client IP");
}

#[tokio::test]
async fn failure_classes_cost_identical_work_and_cache_hits_cost_none() {
    let stack = start(DEFAULT_OPTS).await;
    let (id8, key) = make_key(&stack, RemoteScope::Read).await;
    let (revoked_id8, revoked_key) = make_key(&stack, RemoteScope::Read).await;
    stack
        .svc
        .keys
        .lock()
        .unwrap()
        .get_mut(&revoked_id8)
        .unwrap()
        .revoked_at = Some(1);
    let mut c = Client::new(stack.addr);
    let get = |ip: &'static str, auth: String| (ip, auth);

    // Each case comes from its own client IP so none can trip the other's bucket.
    let wrong_secret = format!("ddk_{id8}_{}", "B".repeat(43));
    let unknown = generate_key().expect("unknown").full;
    let cases = [
        get("198.51.100.1", bearer(&wrong_secret)), // known id, wrong secret
        get("198.51.100.2", bearer(&unknown)),      // unknown id
        get("198.51.100.3", bearer(&revoked_key)),  // revoked id (valid secret!)
    ];
    for (ip, auth) in &cases {
        let before = stack.state.argon2_runs();
        let r = c
            .request(
                "GET",
                "/v1/health",
                &[("Authorization", auth.as_str()), ("X-Forwarded-For", ip)],
                None,
            )
            .await;
        assert_eq!(r.status, 401);
        assert_eq!(
            stack.state.argon2_runs() - before,
            1,
            "every verifier-reaching failure class must cost exactly one Argon2 run"
        );
        assert_eq!(
            r.json()["error"]["message"],
            "authentication required",
            "uniform message"
        );
    }

    // A good key: one run on the miss, then verified-key cache hits cost nothing.
    let auth = bearer(&key);
    let before = stack.state.argon2_runs();
    for _ in 0..5 {
        let r = c
            .request(
                "GET",
                "/v1/health",
                &[
                    ("Authorization", auth.as_str()),
                    ("X-Forwarded-For", "198.51.100.4"),
                ],
                None,
            )
            .await;
        assert_eq!(r.status, 200);
    }
    assert_eq!(
        stack.state.argon2_runs() - before,
        1,
        "cache must absorb repeat verifications"
    );

    // `last_used_at` is persisted at most once per minute per key.
    spin_until(5, || stack.svc.touches.load(Ordering::SeqCst) >= 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        stack.svc.touches.load(Ordering::SeqCst),
        1,
        "touch throttled to 1 / 60 s / key"
    );
}

#[tokio::test]
async fn bounded_argon2_pool_answers_503_retry_after_without_charging_the_bucket() {
    let stack = start(DEFAULT_OPTS).await;
    // 24 concurrent cache-missing guesses from 24 distinct clients: at most 4 hash at once, the
    // rest wait up to 2 s and then get 503 + Retry-After: 1 (never 401-and-charged).
    let addr = stack.addr;
    let mut tasks = Vec::new();
    for i in 0..24u8 {
        tasks.push(tokio::spawn(async move {
            let mut c = Client::new(addr);
            let guess = generate_key().expect("guess").full;
            let auth = bearer(&guess);
            let ip = format!("192.0.2.{}", i + 1);
            c.request(
                "GET",
                "/v1/health",
                &[
                    ("Authorization", auth.as_str()),
                    ("X-Forwarded-For", ip.as_str()),
                ],
                None,
            )
            .await
        }));
    }
    let mut statuses = Vec::new();
    for t in tasks {
        let r = t.await.expect("join");
        if r.status == 503 {
            assert_eq!(r.header("retry-after"), Some("1"));
        }
        statuses.push(r.status);
    }
    assert!(
        statuses.iter().all(|s| matches!(s, 401 | 503)),
        "{statuses:?}"
    );
    assert!(stack.state.limiter.tracked() <= 24);
}

// ---------------------------------------------------------------------------------------------
// 1.7 sessions, cookies, CSRF, Origin; revocation
// ---------------------------------------------------------------------------------------------

fn login_headers(origin: &str) -> Vec<(&str, String)> {
    vec![
        ("Origin", origin.to_owned()),
        ("Content-Type", "application/json".to_owned()),
        ("X-Forwarded-Proto", "https".to_owned()),
    ]
}

async fn login(c: &mut Client, key: &str, extra: &[(&str, &str)]) -> Resp {
    login_at(c, "", key, extra).await
}

async fn login_at(c: &mut Client, base: &str, key: &str, extra: &[(&str, &str)]) -> Resp {
    let hdrs = login_headers(ORIGIN);
    let mut refs: Vec<(&str, &str)> = hdrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    refs.extend_from_slice(extra);
    let body = serde_json::json!({ "key": key }).to_string();
    let path = format!("{base}/v1/auth/session");
    c.request("POST", &path, &refs, Some(body.as_bytes())).await
}

fn cookie_of(resp: &Resp) -> String {
    let sc = resp
        .all("set-cookie")
        .into_iter()
        .next()
        .expect("Set-Cookie");
    sc.split(';').next().expect("cookie pair").to_owned()
}

/// Found by `fuzz_remote_auth_header`: the key of a login is JSON text, so unlike a header it may
/// hold any character, and everybody who reaches the port may send it.
#[tokio::test]
async fn a_login_key_of_the_right_length_with_other_characters_is_only_refused() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Control).await;
    let mut c = Client::new(stack.addr);
    let bad = format!("ddk_1234567\u{420}{}", "A".repeat(43));
    assert_eq!(bad.len(), key.len());
    assert_eq!(login(&mut c, &bad, &[]).await.status, 401);
    assert_eq!(login(&mut c, &key, &[]).await.status, 200);
}

#[tokio::test]
async fn cookie_login_sets_hardened_cookie_and_enforces_origin_csrf_and_rotation() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Control).await;
    let mut c = Client::new(stack.addr);

    // Foreign / missing Origin and wrong content type are refused (login CSRF).
    for origin in [
        "https://evil.example",
        "http://downdeck.example",
        "https://downdeck.example/",
        "null",
    ] {
        let r = login(&mut c, &key, &[]).await; // baseline works
        assert_eq!(r.status, 200);
        let hdrs = login_headers(origin);
        let refs: Vec<(&str, &str)> = hdrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let body = serde_json::json!({ "key": key }).to_string();
        let r = c
            .request("POST", "/v1/auth/session", &refs, Some(body.as_bytes()))
            .await;
        assert_eq!(r.status, 403, "Origin `{origin}` must be refused");
    }
    let body = serde_json::json!({ "key": key }).to_string();
    let r = c
        .request(
            "POST",
            "/v1/auth/session",
            &[
                ("Content-Type", "application/json"),
                ("X-Forwarded-Proto", "https"),
            ],
            Some(body.as_bytes()),
        )
        .await;
    assert_eq!(r.status, 403, "missing Origin");
    let hdrs = [
        ("Origin", ORIGIN),
        ("Content-Type", "text/plain"),
        ("X-Forwarded-Proto", "https"),
    ];
    let r = c
        .request("POST", "/v1/auth/session", &hdrs, Some(body.as_bytes()))
        .await;
    assert_eq!(r.status, 415, "non-JSON content type");

    // Successful login: cookie attributes.
    let r = login(&mut c, &key, &[]).await;
    assert_eq!(r.status, 200);
    let sc = r.all("set-cookie")[0].to_owned();
    assert!(sc.starts_with("__Host-downdeck_session="), "{sc}");
    for attr in ["HttpOnly", "Secure", "SameSite=Strict", "Path=/"] {
        assert!(sc.contains(attr), "cookie lacks `{attr}`: {sc}");
    }
    assert!(
        !sc.to_ascii_lowercase().contains("domain="),
        "__Host- cookies must not set Domain: {sc}"
    );
    let csrf = r.json()["csrf"].as_str().expect("csrf in body").to_owned();
    assert_eq!(csrf.len(), 64);
    let cookie = cookie_of(&r);

    // Session works for reads.
    let info = c
        .request(
            "GET",
            "/v1/auth/session",
            &[("Cookie", cookie.as_str())],
            None,
        )
        .await;
    assert_eq!(info.status, 200);
    assert_eq!(info.json()["scope"], "control");

    // State change: needs CSRF *and* exact Origin.
    let mutate = |origin: Option<&'static str>, csrf: Option<String>| {
        let mut h: Vec<(&'static str, String)> = vec![("Cookie", cookie.clone())];
        if let Some(o) = origin {
            h.push(("Origin", o.to_owned()));
        }
        if let Some(t) = csrf {
            h.push(("X-Downdeck-CSRF", t));
        }
        h
    };
    for (origin, token, expect, why) in [
        (Some(ORIGIN), None, 403, "missing CSRF"),
        (Some(ORIGIN), Some("0".repeat(64)), 403, "wrong CSRF"),
        (None, Some(csrf.clone()), 403, "missing Origin"),
        (
            Some("https://evil.example"),
            Some(csrf.clone()),
            403,
            "foreign Origin",
        ),
        (Some(ORIGIN), Some(csrf.clone()), 200, "valid"),
    ] {
        let h = mutate(origin, token);
        let refs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let r = c
            .request("POST", "/v1/downloads/pause-all", &refs, None)
            .await;
        assert_eq!(r.status, expect, "{why}");
    }
    // Bearer callers are not subject to cookie CSRF rules.
    let auth = bearer(&key);
    let r = c
        .request(
            "POST",
            "/v1/downloads/pause-all",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 200);

    // Re-login with the old cookie rotates the session: the old id dies.
    let r2 = login(&mut c, &key, &[("Cookie", cookie.as_str())]).await;
    assert_eq!(r2.status, 200);
    let cookie2 = cookie_of(&r2);
    assert_ne!(cookie, cookie2);
    let stale = c
        .request(
            "GET",
            "/v1/auth/session",
            &[("Cookie", cookie.as_str())],
            None,
        )
        .await;
    assert_eq!(stale.status, 401, "rotated-out session must be dead");
    let live = c
        .request(
            "GET",
            "/v1/auth/session",
            &[("Cookie", cookie2.as_str())],
            None,
        )
        .await;
    assert_eq!(live.status, 200);

    // Logout destroys the server-side session and expires the cookie.
    let h = [
        ("Cookie", cookie2.as_str()),
        ("Origin", ORIGIN),
        ("X-Downdeck-CSRF", "x"),
    ];
    let out = c.request("DELETE", "/v1/auth/session", &h, None).await;
    assert!(
        out.status == 204 || out.status == 403,
        "logout status {}",
        out.status
    );
}

#[tokio::test]
async fn cookie_login_is_disabled_without_https_origin_or_proxy_vouching() {
    // No public origin configured.
    let stack = start(Opts {
        cookie_login: false,
        ..DEFAULT_OPTS
    })
    .await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;
    let mut c = Client::new(stack.addr);
    let r = login(&mut c, &key, &[]).await;
    assert_eq!(r.status, 403);
    assert!(r.text().contains("cookie_login_disabled"), "{}", r.text());

    // Origin configured, but the (plaintext) proxy hop does not claim HTTPS.
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;
    let mut c = Client::new(stack.addr);
    let body = serde_json::json!({ "key": key }).to_string();
    let r = c
        .request(
            "POST",
            "/v1/auth/session",
            &[("Origin", ORIGIN), ("Content-Type", "application/json")],
            Some(body.as_bytes()),
        )
        .await;
    assert_eq!(r.status, 403);
    assert!(r.text().contains("cookie_login_disabled"));
}

#[tokio::test]
async fn revoking_a_key_kills_its_cached_verification_and_every_cookie_session() {
    let stack = start(DEFAULT_OPTS).await;
    let (id8, key) = make_key(&stack, RemoteScope::Read).await;
    let mut c = Client::new(stack.addr);
    let auth = bearer(&key);

    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    let runs = stack.state.argon2_runs();
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        stack.state.argon2_runs(),
        runs,
        "second call served from the verified-key cache"
    );

    let login_resp = login(&mut c, &key, &[]).await;
    assert_eq!(login_resp.status, 200);
    let cookie = cookie_of(&login_resp);
    let s = c
        .request(
            "GET",
            "/v1/auth/session",
            &[("Cookie", cookie.as_str())],
            None,
        )
        .await;
    assert_eq!(s.status, 200);

    // What `DELETE /v1/remote/keys/{id8}` does: mark revoked + evict cache + evict sessions.
    assert!(
        stack
            .svc
            .keys
            .lock()
            .unwrap()
            .get_mut(&id8)
            .map(|r| r.revoked_at = Some(1))
            .is_some()
    );
    let evicted = stack.state.revoke_key(&id8);
    assert_eq!(evicted, 1, "one cookie session must be evicted");

    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(
        r.status, 401,
        "cached verification must not survive revocation"
    );
    let s = c
        .request(
            "GET",
            "/v1/auth/session",
            &[("Cookie", cookie.as_str())],
            None,
        )
        .await;
    assert_eq!(s.status, 401, "cookie session must not survive revocation");
}

// ---------------------------------------------------------------------------------------------
// P4 proxy trust
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn forwarded_headers_are_ignored_unless_trust_proxy_and_walked_right_to_left() {
    check_forwarded_headers(None).await;
}

/// The lockout and the proxy rules need the peer address, which must survive the prefix removal.
#[tokio::test]
async fn forwarded_headers_and_lockout_work_the_same_below_a_base_path() {
    check_forwarded_headers(Some("/downdeck")).await;
}

async fn check_forwarded_headers(base_path: Option<&'static str>) {
    let health = format!("{}/v1/health", base_path.unwrap_or_default());
    let health = health.as_str();
    // (a) no --trust-proxy: a spoofed XFF can never move a client into a fresh bucket.
    let stack = start(Opts {
        trust_proxy: false,
        base_path,
        ..DEFAULT_OPTS
    })
    .await;
    let mut c = Client::new(stack.addr);
    for i in 0..11u8 {
        let guess = generate_key().expect("g").full;
        let auth = bearer(&guess);
        let ip = format!("10.9.9.{i}");
        let r = c
            .request(
                "GET",
                health,
                &[
                    ("Authorization", auth.as_str()),
                    ("X-Forwarded-For", ip.as_str()),
                ],
                None,
            )
            .await;
        assert_eq!(r.status, 401);
    }
    let guess = generate_key().expect("g").full;
    let auth = bearer(&guess);
    let r = c
        .request(
            "GET",
            health,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "10.77.77.77"),
            ],
            None,
        )
        .await;
    assert_eq!(
        r.status, 429,
        "spoofed X-Forwarded-For must not evade the per-IP lockout"
    );

    // (b) trusted proxy: the right-most untrusted hop is the client; left-hand spoofing is moot.
    let stack = start(Opts {
        base_path,
        ..DEFAULT_OPTS
    })
    .await;
    let mut c = Client::new(stack.addr);
    for i in 0..11u8 {
        let guess = generate_key().expect("g").full;
        let auth = bearer(&guess);
        let spoof = format!("66.66.66.{i}, 7.7.7.7");
        let r = c
            .request(
                "GET",
                health,
                &[
                    ("Authorization", auth.as_str()),
                    ("X-Forwarded-For", spoof.as_str()),
                ],
                None,
            )
            .await;
        assert_eq!(r.status, 401);
    }
    let guess = generate_key().expect("g").full;
    let auth = bearer(&guess);
    let r = c
        .request(
            "GET",
            health,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "8.8.8.8, 7.7.7.7"),
            ],
            None,
        )
        .await;
    assert_eq!(
        r.status, 429,
        "client 7.7.7.7 is locked no matter what the attacker prepends"
    );
    let r = c
        .request(
            "GET",
            health,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "8.8.8.8"),
            ],
            None,
        )
        .await;
    assert_eq!(r.status, 401, "a genuinely different client is not locked");
}

// ---------------------------------------------------------------------------------------------
// WebSocket: Origin + credential, remote sub-caps
// ---------------------------------------------------------------------------------------------

async fn ws_upgrade(addr: SocketAddr, headers: &[(&str, &str)]) -> (u16, Option<TcpStream>) {
    ws_upgrade_at(addr, "/v1/events", headers).await
}

async fn ws_upgrade_at(
    addr: SocketAddr,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, Option<TcpStream>) {
    let mut s = TcpStream::connect(addr).await.expect("connect");
    let mut req = format!(
        "GET {path} HTTP/1.1\r\nHost: downdeck.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.expect("write");
    let mut buf = Vec::new();
    let mut tmp = [0u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = tokio::time::timeout(Duration::from_secs(5), s.read(&mut tmp))
            .await
            .expect("ws response timeout")
            .expect("read");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let status: u16 = String::from_utf8_lossy(&buf)
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    (status, (status == 101).then_some(s))
}

#[tokio::test]
async fn websocket_requires_credential_checks_origin_and_enforces_remote_sub_caps() {
    check_websocket(None).await;
}

#[tokio::test]
async fn websocket_checks_and_sub_caps_are_the_same_below_a_base_path() {
    check_websocket(Some("/downdeck")).await;
}

async fn check_websocket(base_path: Option<&'static str>) {
    let events = format!("{}/v1/events", base_path.unwrap_or_default());
    let events = events.as_str();
    let stack = start(Opts {
        base_path,
        ..DEFAULT_OPTS
    })
    .await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;
    let auth = bearer(&key);

    // Credential required.
    let (st, _) = ws_upgrade_at(stack.addr, events, &[]).await;
    assert_eq!(st, 401);
    // A browser origin that is not the public origin is refused even with a valid key.
    let (st, _) = ws_upgrade_at(
        stack.addr,
        events,
        &[
            ("Authorization", auth.as_str()),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(st, 403);

    // Cookie session + foreign Origin: refused; exact Origin: accepted.
    let mut c = Client::new(stack.addr);
    let cookie = cookie_of(&login_at(&mut c, base_path.unwrap_or_default(), &key, &[]).await);
    let (st, _) = ws_upgrade_at(
        stack.addr,
        events,
        &[
            ("Cookie", cookie.as_str()),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(st, 403);
    let (st, s) = ws_upgrade_at(
        stack.addr,
        events,
        &[("Cookie", cookie.as_str()), ("Origin", ORIGIN)],
    )
    .await;
    assert_eq!(st, 101);
    drop(s);

    // Per-client cap = 4: the 5th simultaneous subscriber from one client address is refused.
    let mut held = Vec::new();
    for _ in 0..4 {
        let (st, s) = ws_upgrade_at(
            stack.addr,
            events,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "198.18.0.1"),
            ],
        )
        .await;
        assert_eq!(st, 101);
        held.push(s);
    }
    let (st, _) = ws_upgrade_at(
        stack.addr,
        events,
        &[
            ("Authorization", auth.as_str()),
            ("X-Forwarded-For", "198.18.0.1"),
        ],
    )
    .await;
    assert_eq!(st, 503, "per-client remote WebSocket cap");

    // Global remote cap = 8: a second client fills it, a third is refused (>= 24 slots stay local).
    for _ in 0..4 {
        let (st, s) = ws_upgrade_at(
            stack.addr,
            events,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "198.18.0.2"),
            ],
        )
        .await;
        assert_eq!(st, 101);
        held.push(s);
    }
    let (st, _) = ws_upgrade_at(
        stack.addr,
        events,
        &[
            ("Authorization", auth.as_str()),
            ("X-Forwarded-For", "198.18.0.3"),
        ],
    )
    .await;
    assert_eq!(st, 503, "global remote WebSocket cap");
    drop(held);
}

// ---------------------------------------------------------------------------------------------
// Responses carry hardening headers; enqueue reaches the service for control keys
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn responses_are_not_cacheable_and_control_scope_reaches_handlers() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Control).await;
    let mut c = Client::new(stack.addr);
    let auth = bearer(&key);
    let r = c
        .request(
            "GET",
            "/v1/health",
            &[("Authorization", auth.as_str())],
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(r.header("referrer-policy"), Some("no-referrer"));
    let body = serde_json::json!({ "url": "https://example.com/a.bin" }).to_string();
    let r = c
        .request(
            "POST",
            "/v1/downloads",
            &[
                ("Authorization", auth.as_str()),
                ("Content-Type", "application/json"),
            ],
            Some(body.as_bytes()),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(stack.svc.enqueues.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------------------------
// Spike S6.1: Argon2id calibration (run with `cargo test --release -p dm-ipc --features remote
// --test remote_stack -- --ignored --nocapture s61`)
// ---------------------------------------------------------------------------------------------

#[test]
#[ignore = "spike S6.1: prints Argon2id ms/hash for the floor parameters on this host"]
fn s61_argon2_floor_parameters_calibration() {
    use dm_ipc::remote::keys::{ARGON2_M_KIB, ARGON2_P, ARGON2_T, verify_secret};
    let secret = "S".repeat(43);
    let phc = hash_secret(&secret).expect("hash");
    let mut samples = Vec::new();
    for _ in 0..25 {
        let t = std::time::Instant::now();
        assert!(verify_secret(&phc, &secret));
        samples.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    println!(
        "S6.1 argon2id m={ARGON2_M_KIB} KiB t={ARGON2_T} p={ARGON2_P}: min {:.2} ms, median {median:.2} ms, max {:.2} ms over {} verifications ({} build)",
        samples[0],
        samples[samples.len() - 1],
        samples.len(),
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
}

// ---------------------------------------------------------------------------------------------
// M6.3 `3.4`: GET /v1/downloads/{id}/peers - addresses are local-only (ruling c)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn peers_are_full_over_local_ipc_and_redacted_over_the_remote_listener() {
    use dm_ipc::{BearerToken, IpcClient, IpcEndpoint, serve_ipc};

    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;

    // Remote: counts + webseed host, never an address.
    let mut c = Client::new(stack.addr);
    let resp = c
        .request(
            "GET",
            "/v1/downloads/abc/peers",
            &[("Authorization", &bearer(&key))],
            None,
        )
        .await;
    assert_eq!(resp.status, 200, "{}", resp.text());
    let body = resp.text();
    assert!(
        !body.contains("203.0.113.7") && !body.contains("198.51.100.9"),
        "{body}"
    );
    let json = resp.json();
    assert_eq!(json["peers_redacted"], true);
    assert_eq!(json["peers"].as_array().map(Vec::len), Some(0));
    assert_eq!(json["peer_count"], 2);
    assert_eq!(json["bytes_from_peers"], 4096);
    assert_eq!(json["webseeds"][0]["host"], "mirror.example.org");
    // Anonymous callers get nothing.
    let anon = c.request("GET", "/v1/downloads/abc/peers", &[], None).await;
    assert_eq!(anon.status, 401);

    // Local IPC (same service): the full list.
    let dir = tempfile::tempdir().expect("tempdir");
    let dirs = dm_platform::resolve_app_dirs(Some(dir.path()), None).expect("dirs");
    let endpoint = IpcEndpoint::from_app_dirs(&dirs).expect("endpoint");
    let token = BearerToken::generate().expect("token");
    let shutdown = CancellationToken::new();
    let service: Arc<dyn dm_ipc::DaemonService> = stack.svc.clone();
    tokio::spawn(serve_ipc(
        endpoint.clone(),
        token.clone(),
        service,
        shutdown.clone(),
    ));
    let local = IpcClient::new(endpoint, token.expose_secret());
    let mut full = None;
    for _ in 0..100 {
        if let Ok(p) = local.download_peers("abc").await {
            full = Some(p);
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    shutdown.cancel();
    let full = full.expect("local IPC answers");
    assert!(!full.peers_redacted);
    assert_eq!(full.peers.len(), 2);
    assert_eq!(full.peers[0].addr, "203.0.113.7:6881");
}

/// Default (no `web-ui`) builds embed and serve nothing: `/` is just an unknown route.
#[cfg(not(feature = "web-ui"))]
#[tokio::test]
async fn default_build_serves_no_web_ui() {
    let stack = start(DEFAULT_OPTS).await;
    let mut c = Client::new(stack.addr);
    for path in ["/", "/index.html", "/assets/app.js", "/favicon.svg"] {
        let r = c.request("GET", path, &[], None).await;
        assert_eq!(r.status, 404, "{path}");
        assert!(r.header("content-security-policy").is_none(), "{path}");
        assert!(!r.text().contains("<div id=\"app\">"), "{path}");
    }
}

#[tokio::test]
async fn a_key_revoked_while_its_verification_is_in_flight_is_never_accepted() {
    for via_login in [false, true] {
        let stack = start(DEFAULT_OPTS).await;
        let (id8, key) = make_key(&stack, RemoteScope::Read).await;
        // The record handed to the verifier is the one from before the revocation.
        let state = Arc::clone(&stack.state);
        *stack.svc.after_key_lookup.lock().unwrap() = Some(Box::new(move || {
            state.revoke_key(&id8);
        }));
        let mut c = Client::new(stack.addr);
        let auth = bearer(&key);
        let headers = [("Authorization", auth.as_str())];

        let r = if via_login {
            login(&mut c, &key, &[]).await
        } else {
            c.request("GET", "/v1/health", &headers, None).await
        };
        assert_eq!(r.status, 401, "via_login={via_login}: {}", r.text());
        assert!(r.all("set-cookie").is_empty(), "no session may be issued");
        // And nothing was left behind in the verified-key cache.
        let r = c.request("GET", "/v1/health", &headers, None).await;
        assert_eq!(r.status, 401, "via_login={via_login}: {}", r.text());
    }
}

#[tokio::test]
async fn revoking_a_key_closes_its_open_event_socket() {
    let stack = start(DEFAULT_OPTS).await;
    let (id8, key) = make_key(&stack, RemoteScope::Read).await;
    let auth = bearer(&key);
    let (status, socket) = ws_upgrade(stack.addr, &[("Authorization", auth.as_str())]).await;
    assert_eq!(status, 101);
    let mut socket = socket.expect("open socket");

    stack.state.revoke_key(&id8);
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        let mut buf = [0u8; 1024];
        while socket.read(&mut buf).await.is_ok_and(|n| n > 0) {}
    })
    .await;
    assert!(closed.is_ok(), "the socket stayed open after revocation");
}
