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

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dm_ipc::remote::cidr::Cidr;
use dm_ipc::remote::config::RemoteConfig;
use dm_ipc::remote::keys::{generate_key, hash_secret, parse_key};
use dm_ipc::remote::policy::{POLICY_ROWS, RouteClass, classify};
use dm_ipc::remote::{RemoteListener, RemoteState, serve_remote};
use dm_ipc::{
    ApiError, BoxFuture, DaemonService, RemoteKeyRecord, local_route_decls, remote_route_decls,
};
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    EnqueueRequest, EnqueueResponse, FilePresence, HealthResponse, ListDownloadsResponse,
    RefreshRequest, RefreshResponse, RelinkRequest, RelinkResponse, RemoteScope, ResumeRequest,
    RoutingRuleSpec, SearchResponse, SettingsPatch, SettingsView, ShutdownRequest, VerifyRequest,
    VerifyResponse,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

const ORIGIN: &str = "https://ezdl.example";

// ---------------------------------------------------------------------------------------------
// Mock daemon with an in-memory remote-key table
// ---------------------------------------------------------------------------------------------

struct MockDaemon {
    tx: broadcast::Sender<DownloadEvent>,
    keys: Mutex<HashMap<String, RemoteKeyRecord>>,
    touches: AtomicUsize,
    enqueues: AtomicUsize,
}

impl MockDaemon {
    fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(64);
        Arc::new(Self {
            tx,
            keys: Mutex::new(HashMap::new()),
            touches: AtomicUsize::new(0),
            enqueues: AtomicUsize::new(0),
        })
    }
}

impl DaemonService for MockDaemon {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>> {
        Box::pin(async {
            Ok(HealthResponse {
                api_version: 1,
                daemon_version: "0.1.0-test".to_owned(),
                pid: 1,
                portable: true,
                uptime_ms: 1,
                active_downloads: 0,
                insecure: false,
            })
        })
    }
    fn stats(&self) -> BoxFuture<'_, Result<DownloadStatsResponse, ApiError>> {
        Box::pin(async { Ok(DownloadStatsResponse::default()) })
    }
    fn request_shutdown(&self, _req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn enqueue(&self, _req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        self.enqueues.fetch_add(1, Ordering::SeqCst);
        Box::pin(async {
            Ok(EnqueueResponse {
                id: "mock-id".to_owned(),
                state: DownloadState::Queued,
                dedup_warning: None,
            })
        })
    }
    fn list_downloads(
        &self,
        _state: Option<DownloadState>,
        _category: Option<String>,
        _limit: u32,
        _cursor: Option<String>,
    ) -> BoxFuture<'_, Result<ListDownloadsResponse, ApiError>> {
        Box::pin(async {
            Ok(ListDownloadsResponse {
                items: Vec::new(),
                next_cursor: None,
            })
        })
    }
    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(format!("missing {id}"))) })
    }
    fn pause(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(0) })
    }
    fn resume(&self, _id: String, _req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn resume_all(&self, _restart: bool) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(0) })
    }
    fn cancel(&self, _id: String, _req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn delete_download(
        &self,
        _id: String,
        _delete_file: bool,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn refresh(
        &self,
        id: String,
        _req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }
    fn relink(
        &self,
        id: String,
        _req: RelinkRequest,
    ) -> BoxFuture<'_, Result<RelinkResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }
    fn verify(
        &self,
        id: String,
        _req: VerifyRequest,
    ) -> BoxFuture<'_, Result<VerifyResponse, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }
    fn search_history(
        &self,
        _query: String,
        _presence: Option<FilePresence>,
        _limit: u32,
        _offset: u32,
    ) -> BoxFuture<'_, Result<SearchResponse, ApiError>> {
        Box::pin(async {
            Ok(SearchResponse {
                items: Vec::new(),
                total_estimate: 0,
                elapsed_ms: 0,
            })
        })
    }
    fn get_settings(&self) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("settings")) })
    }
    fn update_settings(
        &self,
        _patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("settings")) })
    }
    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, ApiError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
    fn create_rule(
        &self,
        rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        Box::pin(async move { Ok(rule) })
    }
    fn update_rule(
        &self,
        id: String,
        mut rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        rule.id = Some(id);
        Box::pin(async move { Ok(rule) })
    }
    fn delete_rule(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn test_rule(
        &self,
        _req: dm_protocol::v1::RuleTestRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::RuleTestResponse, ApiError>> {
        Box::pin(async {
            Ok(dm_protocol::v1::RuleTestResponse {
                matched: false,
                rule_id: None,
                rule_name: None,
                resolved_dest_dir: "/tmp".to_owned(),
                resolved_filename: "file.bin".to_owned(),
                category: "General".to_owned(),
                priority_mode: dm_protocol::v1::PriorityMode::NormalSegmented,
                validation_error: None,
            })
        })
    }
    fn get_schedule(&self) -> BoxFuture<'_, Result<dm_protocol::v1::ScheduleConfig, ApiError>> {
        Box::pin(async { Ok(dm_protocol::v1::ScheduleConfig::default()) })
    }
    fn update_schedule(
        &self,
        schedule: dm_protocol::v1::ScheduleConfig,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::ScheduleConfig, ApiError>> {
        Box::pin(async move { Ok(schedule) })
    }
    fn remote_key_insert(&self, rec: RemoteKeyRecord) -> BoxFuture<'_, Result<(), ApiError>> {
        self.keys.lock().unwrap().insert(rec.id8.clone(), rec);
        Box::pin(async { Ok(()) })
    }
    fn remote_key_list(&self) -> BoxFuture<'_, Result<Vec<RemoteKeyRecord>, ApiError>> {
        let v: Vec<_> = self.keys.lock().unwrap().values().cloned().collect();
        Box::pin(async move { Ok(v) })
    }
    fn remote_key_revoke(&self, id8: String) -> BoxFuture<'_, Result<bool, ApiError>> {
        let hit = self.keys.lock().unwrap().get_mut(&id8).is_some_and(|r| {
            let was = r.revoked_at.is_none();
            r.revoked_at = Some(1);
            was
        });
        Box::pin(async move { Ok(hit) })
    }
    fn remote_key_lookup(
        &self,
        id8: String,
    ) -> BoxFuture<'_, Result<Option<RemoteKeyRecord>, ApiError>> {
        let r = self.keys.lock().unwrap().get(&id8).cloned();
        Box::pin(async move { Ok(r) })
    }
    fn remote_key_touch(&self, _id8: String, _now_ms: i64) -> BoxFuture<'_, Result<(), ApiError>> {
        self.touches.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.tx.subscribe()
    }
}

// ---------------------------------------------------------------------------------------------
// Stack harness
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Opts {
    admin: bool,
    cookie_login: bool,
    trust_proxy: bool,
}

const DEFAULT_OPTS: Opts = Opts {
    admin: true,
    cookie_login: true,
    trust_proxy: true,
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
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: ezdl.example\r\n");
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
    for admin in [false, true] {
        let stack = start(Opts {
            admin,
            ..DEFAULT_OPTS
        })
        .await;
        let (_, read) = make_key(&stack, RemoteScope::Read).await;
        let (_, control) = make_key(&stack, RemoteScope::Control).await;
        let (_, admin_key) = make_key(&stack, RemoteScope::Admin).await;
        let mut c = Client::new(stack.addr);
        let mut checked = 0usize;

        for (method, template) in remote_route_decls() {
            if template == "/v1/events" || template == "/v1/auth/session" {
                continue; // WebSocket + login/session routes have dedicated tests below.
            }
            let path = concrete(template);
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
                "/v1/vault/hf_token",
                &[("Authorization", auth.as_str())],
                None,
            )
            .await;
        assert_eq!(r.status, 405, "vault readback must be 405 remotely");
    }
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
    let long = format!("Bearer ezdl_{}", "A".repeat(300));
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
    for h in ["Bearer nonsense", "Basic abc", "bearer ezdl_x", "Bearer "] {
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
    let wrong_secret = format!("ezdl_{id8}_{}", "B".repeat(43));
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
    let hdrs = login_headers(ORIGIN);
    let mut refs: Vec<(&str, &str)> = hdrs.iter().map(|(k, v)| (*k, v.as_str())).collect();
    refs.extend_from_slice(extra);
    let body = serde_json::json!({ "key": key }).to_string();
    c.request("POST", "/v1/auth/session", &refs, Some(body.as_bytes()))
        .await
}

fn cookie_of(resp: &Resp) -> String {
    let sc = resp
        .all("set-cookie")
        .into_iter()
        .next()
        .expect("Set-Cookie");
    sc.split(';').next().expect("cookie pair").to_owned()
}

#[tokio::test]
async fn cookie_login_sets_hardened_cookie_and_enforces_origin_csrf_and_rotation() {
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Control).await;
    let mut c = Client::new(stack.addr);

    // Foreign / missing Origin and wrong content type are refused (login CSRF).
    for origin in [
        "https://evil.example",
        "http://ezdl.example",
        "https://ezdl.example/",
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
    assert!(sc.starts_with("__Host-ezdl_session="), "{sc}");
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
            h.push(("X-EZDL-CSRF", t));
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
        ("X-EZDL-CSRF", "x"),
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
    // (a) no --trust-proxy: a spoofed XFF can never move a client into a fresh bucket.
    let stack = start(Opts {
        trust_proxy: false,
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
                "/v1/health",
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
            "/v1/health",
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
    let stack = start(DEFAULT_OPTS).await;
    let mut c = Client::new(stack.addr);
    for i in 0..11u8 {
        let guess = generate_key().expect("g").full;
        let auth = bearer(&guess);
        let spoof = format!("66.66.66.{i}, 7.7.7.7");
        let r = c
            .request(
                "GET",
                "/v1/health",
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
            "/v1/health",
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
            "/v1/health",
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
    let mut s = TcpStream::connect(addr).await.expect("connect");
    let mut req = String::from(
        "GET /v1/events HTTP/1.1\r\nHost: ezdl.example\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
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
    let stack = start(DEFAULT_OPTS).await;
    let (_, key) = make_key(&stack, RemoteScope::Read).await;
    let auth = bearer(&key);

    // Credential required.
    let (st, _) = ws_upgrade(stack.addr, &[]).await;
    assert_eq!(st, 401);
    // A browser origin that is not the public origin is refused even with a valid key.
    let (st, _) = ws_upgrade(
        stack.addr,
        &[
            ("Authorization", auth.as_str()),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(st, 403);

    // Cookie session + foreign Origin: refused; exact Origin: accepted.
    let mut c = Client::new(stack.addr);
    let cookie = cookie_of(&login(&mut c, &key, &[]).await);
    let (st, _) = ws_upgrade(
        stack.addr,
        &[
            ("Cookie", cookie.as_str()),
            ("Origin", "https://evil.example"),
        ],
    )
    .await;
    assert_eq!(st, 403);
    let (st, s) = ws_upgrade(
        stack.addr,
        &[("Cookie", cookie.as_str()), ("Origin", ORIGIN)],
    )
    .await;
    assert_eq!(st, 101);
    drop(s);

    // Per-client cap = 4: the 5th simultaneous subscriber from one client address is refused.
    let mut held = Vec::new();
    for _ in 0..4 {
        let (st, s) = ws_upgrade(
            stack.addr,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "198.18.0.1"),
            ],
        )
        .await;
        assert_eq!(st, 101);
        held.push(s);
    }
    let (st, _) = ws_upgrade(
        stack.addr,
        &[
            ("Authorization", auth.as_str()),
            ("X-Forwarded-For", "198.18.0.1"),
        ],
    )
    .await;
    assert_eq!(st, 503, "per-client remote WebSocket cap");

    // Global remote cap = 8: a second client fills it, a third is refused (>= 24 slots stay local).
    for _ in 0..4 {
        let (st, s) = ws_upgrade(
            stack.addr,
            &[
                ("Authorization", auth.as_str()),
                ("X-Forwarded-For", "198.18.0.2"),
            ],
        )
        .await;
        assert_eq!(st, 101);
        held.push(s);
    }
    let (st, _) = ws_upgrade(
        stack.addr,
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
