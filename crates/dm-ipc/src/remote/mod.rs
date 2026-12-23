//! Phase 6 authenticated remote transport (feature `remote`, default OFF).
//!
//! The remote listener serves the **same** handlers as the local IPC router behind a separate
//! middleware stack: P1 credential verification (size gate, failure bucket, verified-key cache,
//! bounded Argon2id), cookie sessions + CSRF, the deny-by-default route policy, WebSocket
//! sub-caps and the `--remote-dest-root` caller context. The local stack is unchanged.

pub(crate) mod base_path;
pub mod cidr;
pub mod config;
pub mod keys;
pub mod limiter;
pub mod policy;
pub mod sessions;
pub mod tls;
#[cfg(feature = "web-ui")]
pub mod web_ui;

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::header::{
    AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, COOKIE, ORIGIN, REFERRER_POLICY, RETRY_AFTER,
    SET_COOKIE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use dm_protocol::v1::{AuthSessionInfo, AuthSessionRequest, AuthSessionResponse, RemoteScope};
use dm_protocol::{ErrorCode, Redacted};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::caller::{self, RemoteCaller};
use crate::error::IpcError;
use crate::server::{ApiError, AppState, BearerToken, DaemonService};

pub use config::{ConfigError, RemoteArgs, RemoteConfig};
pub use tls::{PeerAddr, RemoteListener, load_server_config};

use self::cidr::resolve_client;
use self::config::normalize_public_origin;
use self::keys::{
    MAX_CREDENTIAL_BYTES, VerifiedKeyCache, dummy_phc, key_digest, parse_bearer, parse_key,
    verify_secret,
};
use self::limiter::FailureLimiter;
use self::policy::{POLICY_ROWS, RouteClass, classify};
use self::sessions::{SessionStore, parse_cookie, tokens_equal};

/// CSRF header required on state-changing cookie-authenticated requests.
pub const CSRF_HEADER: &str = "x-downdeck-csrf";
/// Concurrent Argon2id verifications.
pub const ARGON2_CONCURRENCY: usize = 4;
/// How long a verification waits for an Argon2 permit before answering `503`.
pub const ARGON2_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(2);
/// Minimum spacing between persisted `last_used_at` writes per key.
pub const LAST_USED_PERSIST_INTERVAL: Duration = Duration::from_secs(60);
/// Remote WebSocket subscribers in total / per client (inside `MAX_WS_SUBSCRIBERS`).
pub const REMOTE_WS_TOTAL: usize = 8;
pub const REMOTE_WS_PER_CLIENT: u32 = 4;

/// Per-client / total caps for remote WebSocket subscribers (P5).
#[derive(Debug)]
struct WsCaps {
    total: Arc<Semaphore>,
    counts: Arc<Mutex<HashMap<String, u32>>>,
}

/// Held for the lifetime of an upgraded remote WebSocket.
#[derive(Debug)]
pub struct RemoteWsGuard {
    _total: OwnedSemaphorePermit,
    counts: Arc<Mutex<HashMap<String, u32>>>,
    keys: Vec<String>,
    /// The key that opened the socket and the revoked set, so revocation also closes it.
    watch: Option<(String, Arc<Mutex<HashSet<String>>>)>,
}

impl crate::server::WsLease for RemoteWsGuard {
    fn revoked(&self) -> bool {
        self.watch.as_ref().is_some_and(|(id8, revoked)| {
            revoked
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(id8)
        })
    }
}

impl Drop for RemoteWsGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.counts.lock() {
            for k in &self.keys {
                if let Some(n) = map.get_mut(k) {
                    *n = n.saturating_sub(1);
                    if *n == 0 {
                        map.remove(k);
                    }
                }
            }
        }
    }
}

impl WsCaps {
    fn try_acquire(&self, keys: Vec<String>) -> Option<RemoteWsGuard> {
        let total = Arc::clone(&self.total).try_acquire_owned().ok()?;
        let mut map = self.counts.lock().ok()?;
        if keys
            .iter()
            .any(|k| map.get(k).copied().unwrap_or(0) >= REMOTE_WS_PER_CLIENT)
        {
            return None;
        }
        for k in &keys {
            *map.entry(k.clone()).or_insert(0) += 1;
        }
        drop(map);
        Some(RemoteWsGuard {
            _total: total,
            counts: Arc::clone(&self.counts),
            keys,
            watch: None,
        })
    }
}

/// Why credential verification failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    /// Per-IP lockout; carries `Retry-After` seconds.
    Locked(u64),
    /// Argon2 permit not available within the acquire timeout (not charged to the caller).
    Busy,
    /// Uniform credential failure.
    Unauthorized,
}

/// Shared remote-listener state (one per daemon).
pub struct RemoteState {
    pub cfg: RemoteConfig,
    pub cache: VerifiedKeyCache,
    pub sessions: SessionStore,
    /// Keys revoked since start. Ids are random and never reissued.
    revoked: Arc<Mutex<HashSet<String>>>,
    pub limiter: FailureLimiter,
    argon_sem: Arc<Semaphore>,
    dummy_phc: String,
    touched: Mutex<HashMap<String, Instant>>,
    argon_runs: AtomicU64,
    ws: WsCaps,
}

impl std::fmt::Debug for RemoteState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteState")
            .field("cfg", &self.cfg)
            .finish_non_exhaustive()
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl RemoteState {
    /// Builds the state (computes the dummy Argon2 verifier with the real-key parameters).
    pub fn new(cfg: RemoteConfig) -> Result<Arc<Self>, IpcError> {
        Ok(Arc::new(Self {
            cfg,
            cache: VerifiedKeyCache::default(),
            sessions: SessionStore::default(),
            revoked: Arc::new(Mutex::new(HashSet::new())),
            limiter: FailureLimiter::default(),
            argon_sem: Arc::new(Semaphore::new(ARGON2_CONCURRENCY)),
            dummy_phc: dummy_phc()?,
            touched: Mutex::new(HashMap::new()),
            argon_runs: AtomicU64::new(0),
            ws: WsCaps {
                total: Arc::new(Semaphore::new(REMOTE_WS_TOTAL)),
                counts: Arc::new(Mutex::new(HashMap::new())),
            },
        }))
    }

    /// Number of Argon2id verifications executed so far (tests prove lockout bypasses Argon2).
    pub fn argon2_runs(&self) -> u64 {
        self.argon_runs.load(Ordering::Relaxed)
    }

    /// Immediately invalidates a key: verified-key cache AND every cookie session it issued.
    pub fn revoke_key(&self, id8: &str) -> usize {
        // Held until the eviction is done, so a verification in flight cannot re-add the key.
        let mut revoked = self.revoked.lock().unwrap_or_else(PoisonError::into_inner);
        revoked.insert(id8.to_owned());
        self.cache.evict_id8(id8);
        if let Ok(mut t) = self.touched.lock() {
            t.remove(id8);
        }
        self.sessions.revoke_key(id8)
    }

    /// Clears all in-memory credentials (shutdown).
    pub fn shutdown(&self) {
        self.cache.clear();
        self.sessions.clear();
    }

    /// P1 verification pipeline for a raw `ddk_<id8>_<secret43>` key.
    pub async fn verify_raw_key(
        &self,
        raw: &str,
        ip: IpAddr,
        service: &Arc<dyn DaemonService>,
    ) -> Result<(String, RemoteScope), AuthError> {
        let now = Instant::now();
        // 1. size gate BEFORE any parsing / hashing.
        if raw.len() > MAX_CREDENTIAL_BYTES {
            self.limiter.record_failure(ip, now);
            return Err(AuthError::Unauthorized);
        }
        // 2. per-IP failure bucket BEFORE any cost.
        if let Err(retry) = self.limiter.check(ip, now) {
            return Err(AuthError::Locked(retry));
        }
        let Some(parsed) = parse_key(raw) else {
            self.limiter.record_failure(ip, now);
            return Err(AuthError::Unauthorized);
        };
        // 3. verified-key cache (constant-time scan, no early exit).
        let digest = key_digest(raw);
        if let Some(hit) = self.cache.lookup(&digest, now) {
            self.limiter.record_success(ip);
            return Ok(hit);
        }
        // 4. record lookup, then bounded Argon2 (dummy verifier for unknown / revoked ids).
        let record = match service.remote_key_lookup(parsed.id8.to_owned()).await {
            Ok(r) => r.filter(|r| r.revoked_at.is_none()),
            Err(_) => None,
        };
        let Ok(Ok(permit)) = tokio::time::timeout(
            ARGON2_ACQUIRE_TIMEOUT,
            Arc::clone(&self.argon_sem).acquire_owned(),
        )
        .await
        else {
            return Err(AuthError::Busy);
        };
        let real = record.is_some();
        let phc = record
            .as_ref()
            .map_or_else(|| self.dummy_phc.clone(), |r| r.phc.clone());
        let secret = parsed.secret.to_owned();
        self.argon_runs.fetch_add(1, Ordering::Relaxed);
        let ok = tokio::task::spawn_blocking(move || {
            let ok = verify_secret(&phc, &secret);
            drop(permit);
            ok
        })
        .await
        .unwrap_or(false);
        if !(ok && real) {
            self.limiter.record_failure(ip, Instant::now());
            return Err(AuthError::Unauthorized);
        }
        let Some(record) = record else {
            return Err(AuthError::Unauthorized);
        };
        let now = Instant::now();
        // The key may have been revoked while Argon2 ran on the record read before it.
        self.unless_revoked(&record.id8, || {
            self.cache.insert(digest, &record.id8, record.scope, now);
        })
        .ok_or(AuthError::Unauthorized)?;
        self.limiter.record_success(ip);
        self.touch_if_due(&record.id8, now, service);
        Ok((record.id8, record.scope))
    }

    /// Runs `f` only if `id8` has not been revoked, with revocation held off until it returns.
    fn unless_revoked<T>(&self, id8: &str, f: impl FnOnce() -> T) -> Option<T> {
        let revoked = self.revoked.lock().unwrap_or_else(PoisonError::into_inner);
        (!revoked.contains(id8)).then(f)
    }

    fn touch_if_due(&self, id8: &str, now: Instant, service: &Arc<dyn DaemonService>) {
        let due = self.touched.lock().is_ok_and(|mut t| {
            let due = t
                .get(id8)
                .is_none_or(|last| now.duration_since(*last) >= LAST_USED_PERSIST_INTERVAL);
            if due {
                t.insert(id8.to_owned(), now);
            }
            due
        });
        if due {
            let svc = Arc::clone(service);
            let id = id8.to_owned();
            tokio::spawn(async move {
                let _ = svc.remote_key_touch(id, now_ms()).await;
            });
        }
    }
}

/// Resolved client address for the request (after P4 trusted-proxy handling).
#[derive(Debug, Clone, Copy)]
pub struct ClientIp {
    pub ip: IpAddr,
    pub via_trusted_proxy: bool,
}

/// The authenticated principal of a remote request.
#[derive(Debug, Clone)]
pub struct RemoteIdentity {
    pub id8: String,
    pub scope: RemoteScope,
    pub session_expires_in: Option<Duration>,
}

fn secure_headers(mut resp: Response) -> Response {
    let h = resp.headers_mut();
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    resp
}

fn api_err(status: StatusCode, code: ErrorCode, msg: &'static str, retryable: bool) -> Response {
    secure_headers(ApiError::new(status, code, msg, retryable).into_response())
}

fn unauthorized() -> Response {
    api_err(
        StatusCode::UNAUTHORIZED,
        ErrorCode::Unauthorized,
        "authentication required",
        false,
    )
}

fn forbidden(msg: &'static str) -> Response {
    api_err(StatusCode::FORBIDDEN, ErrorCode::Unauthorized, msg, false)
}

fn too_many(retry_after: u64) -> Response {
    let mut r = api_err(
        StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::Unauthorized,
        "too many failed authentication attempts",
        true,
    );
    if let Ok(v) = HeaderValue::from_str(&retry_after.to_string()) {
        r.headers_mut().insert(RETRY_AFTER, v);
    }
    r
}

fn busy() -> Response {
    let mut r = api_err(
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Conflict,
        "credential verifier is busy, retry shortly",
        true,
    );
    r.headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("1"));
    r
}

fn auth_error_response(e: AuthError) -> Response {
    match e {
        AuthError::Locked(s) => too_many(s),
        AuthError::Busy => busy(),
        AuthError::Unauthorized => unauthorized(),
    }
}

/// `true` when the query string carries a credential-looking parameter (`token`, `key`, …).
#[must_use]
pub fn query_has_secret_param(query: &str) -> bool {
    query.split('&').any(|pair| {
        let name = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
        matches!(
            name.as_str(),
            "token" | "key" | "access_token" | "api_key" | "apikey" | "authorization" | "session"
        )
    })
}

/// The answer to a request that carries a credential in its URL.
fn refuse_secret_query(uri: &axum::http::Uri) -> Option<Response> {
    uri.query().is_some_and(query_has_secret_param).then(|| {
        api_err(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidUrl,
            "credentials must not be sent in the URL",
            false,
        )
    })
}

fn is_state_changing(m: &Method) -> bool {
    !matches!(*m, Method::GET | Method::HEAD | Method::OPTIONS)
}

fn origin_matches(headers: &HeaderMap, expected: Option<&str>) -> bool {
    let Some(expected) = expected else {
        return false;
    };
    let mut it = headers.get_all(ORIGIN).iter();
    let (Some(first), None) = (it.next(), it.next()) else {
        return false;
    };
    first
        .to_str()
        .ok()
        .and_then(|o| normalize_public_origin(o).ok())
        .is_some_and(|o| o == expected)
}

/// The remote middleware (see module docs for the exact order of checks).
#[allow(clippy::too_many_lines)]
pub(crate) async fn remote_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    let Some(remote) = state.remote.clone() else {
        return secure_headers(
            ApiError::not_found("remote listener not configured").into_response(),
        );
    };
    let now = Instant::now();

    // (0) credentials in URLs are refused outright and never logged - before ANYTHING is served,
    // so `GET /?token=...` is a 400 even for the embedded Web UI.
    if let Some(refusal) = refuse_secret_query(req.uri()) {
        return refusal;
    }

    // (1) the embedded Web UI (feature `web-ui`): static, same-origin, no credential, never /v1/*.
    #[cfg(feature = "web-ui")]
    if let Some(resp) = web_ui::serve(req.method(), req.uri().path()) {
        return resp;
    }

    // (2) client address (P4).
    let peer = req
        .extensions()
        .get::<ConnectInfo<PeerAddr>>()
        .map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |c| c.0.0.ip());
    let xff: Vec<&str> = req
        .headers()
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let client = resolve_client(
        peer,
        &xff,
        remote.cfg.trust_proxy,
        &remote.cfg.trusted_proxy_cidrs,
    );
    let client_ip = ClientIp {
        ip: client.ip,
        via_trusted_proxy: client.via_trusted_proxy,
    };
    req.extensions_mut().insert(client_ip);

    // (3) deny-by-default route policy.
    let method = req.method().clone();
    let Some(template) = req
        .extensions()
        .get::<MatchedPath>()
        .map(|m| m.as_str().to_owned())
    else {
        return secure_headers(ApiError::not_found("not found").into_response());
    };
    let Some(class) = classify(method.as_str(), &template) else {
        // A known template reached with a method that has no policy row (for example the
        // deliberately absent `GET /v1/vault/{kind}`) is a 405, anything else a 404.
        if POLICY_ROWS.iter().any(|(_, t)| *t == template) {
            return api_err(
                StatusCode::METHOD_NOT_ALLOWED,
                ErrorCode::InvalidUrl,
                "method not allowed",
                false,
            );
        }
        return secure_headers(ApiError::not_found("not found").into_response());
    };
    match class {
        RouteClass::LocalOnly => {
            return secure_headers(ApiError::not_found("not found").into_response());
        }
        RouteClass::Admin if !remote.cfg.remote_admin => {
            return forbidden("admin routes are disabled on the remote listener");
        }
        _ => {}
    }

    // (4) per-IP failure bucket BEFORE any credential work.
    if let Err(retry) = remote.limiter.check(client.ip, now) {
        return too_many(retry);
    }

    let dest_root = remote.cfg.dest_root.clone();
    let is_ws = template == "/v1/events";

    if class == RouteClass::Public {
        let resp = caller::scope(RemoteCaller { dest_root }, next.run(req)).await;
        return secure_headers(resp);
    }

    // (5) authenticate: Bearer API key or cookie session.
    let auth_values: Vec<&HeaderValue> = req.headers().get_all(AUTHORIZATION).iter().collect();
    let session_id =
        extract_session_cookie(req.headers(), &remote.cfg.cookie_name).map(ToOwned::to_owned);

    let (identity, csrf_expected, session_key) = if auth_values.len() > 1 {
        remote.limiter.record_failure(client.ip, now);
        return unauthorized();
    } else if let Some(h) = auth_values.first() {
        let Some(token) = h.to_str().ok().and_then(parse_bearer) else {
            remote.limiter.record_failure(client.ip, now);
            return unauthorized();
        };
        match remote
            .verify_raw_key(token, client.ip, &state.service)
            .await
        {
            Ok((id8, scope)) => (
                RemoteIdentity {
                    id8,
                    scope,
                    session_expires_in: None,
                },
                None,
                None,
            ),
            Err(e) => return auth_error_response(e),
        }
    } else if let Some(sid) = session_id.as_deref() {
        let Some(v) = remote.sessions.lookup(sid, now) else {
            remote.limiter.record_failure(client.ip, now);
            return unauthorized();
        };
        (
            RemoteIdentity {
                id8: v.key_id8,
                scope: v.scope,
                session_expires_in: Some(v.expires_in),
            },
            Some(v.csrf),
            Some(v.session_key),
        )
    } else {
        return unauthorized();
    };

    // (6) scope.
    if let Some(required) = class.required_scope()
        && identity.scope < required
    {
        return forbidden("API key scope is insufficient for this route");
    }

    // (7) cookie-session CSRF + exact Origin on state-changing requests; WS Origin on upgrade.
    let public_origin = remote.cfg.public_origin.as_deref();
    if let Some(csrf) = csrf_expected.as_deref() {
        if (is_state_changing(&method) || is_ws) && !origin_matches(req.headers(), public_origin) {
            return forbidden("Origin is not allowed");
        }
        if is_state_changing(&method) {
            let ok = req
                .headers()
                .get(HeaderName::from_static(CSRF_HEADER))
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| tokens_equal(v, csrf));
            if !ok {
                return forbidden("missing or invalid CSRF token");
            }
        }
    } else if is_ws
        && req.headers().contains_key(ORIGIN)
        && !origin_matches(req.headers(), public_origin)
    {
        return forbidden("Origin is not allowed");
    }

    // (8) remote WebSocket sub-caps (inside the global 32).
    if is_ws {
        let mut keys = vec![format!("ip:{}", client.ip)];
        if let Some(sk) = &session_key {
            keys.push(format!("sess:{sk}"));
        }
        let Some(mut guard) = remote.ws.try_acquire(keys) else {
            let mut r = api_err(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Conflict,
                "remote WebSocket subscriber limit reached",
                true,
            );
            r.headers_mut()
                .insert(RETRY_AFTER, HeaderValue::from_static("5"));
            return r;
        };
        req.extensions_mut().insert(crate::server::WsExtra::with({
            guard.watch = Some((identity.id8.clone(), Arc::clone(&remote.revoked)));
            guard
        }));
    }

    req.extensions_mut().insert(identity);
    let resp = caller::scope(RemoteCaller { dest_root }, next.run(req)).await;
    secure_headers(resp)
}

/// Maximum combined size of every `Cookie:` field of one request.
const MAX_COOKIE_BYTES: usize = 8192;

/// Extracts the value of the session cookie `name` from ALL `Cookie:` header fields of a request.
///
/// HTTP/2 (RFC 9113 §8.2.3) lets a client split the cookie list across several `cookie` fields
/// (the ALPN `h2` listener serves such clients), so reading only the first field would silently
/// drop the session. Fail-closed rules: the combined size is capped at 8192 bytes; a field that is
/// not visible ASCII (no invalid UTF-8, no control characters) rejects the whole header set; the
/// session cookie appearing with two different values is ambiguous and yields `None`.
pub(crate) fn extract_session_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut total = 0usize;
    let mut found: Option<&str> = None;
    for field in headers.get_all(COOKIE) {
        total = total.checked_add(field.len())?;
        if total > MAX_COOKIE_BYTES {
            return None;
        }
        let text = field.to_str().ok()?;
        if text.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return None;
        }
        if let Some(v) = parse_cookie(text, name) {
            match found {
                Some(prev) if prev != v => return None,
                _ => found = Some(v),
            }
        }
    }
    found
}

/// `Path=/` even below a base path: the `__Host-` prefix requires it.
fn cookie_header_value(name: &str, id: &str, clear: bool) -> String {
    if clear {
        format!("{name}=; HttpOnly; Secure; SameSite=Strict; Path=/; Max-Age=0")
    } else {
        format!("{name}={id}; HttpOnly; Secure; SameSite=Strict; Path=/")
    }
}

fn json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let essence = v.split(';').next().unwrap_or("").trim();
            essence.eq_ignore_ascii_case("application/json")
        })
}

/// `POST /v1/auth/session` — exchanges an API key for a cookie session.
pub(crate) async fn handle_login(
    State(state): State<AppState>,
    Extension(client): Extension<ClientIp>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(remote) = state.remote.clone() else {
        return secure_headers(ApiError::not_found("not found").into_response());
    };
    let disabled = || forbidden("cookie_login_disabled");
    if !remote.cfg.cookie_login {
        return disabled();
    }
    // Plaintext loopback behind a trusted proxy: the proxy must vouch for HTTPS.
    if !remote.cfg.tls {
        let https = client.via_trusted_proxy
            && headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"));
        if !https {
            return disabled();
        }
    }
    // Login CSRF: exact Origin required.
    if !origin_matches(&headers, remote.cfg.public_origin.as_deref()) {
        return forbidden("Origin is not allowed");
    }
    if !json_content_type(&headers) {
        return api_err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            ErrorCode::InvalidUrl,
            "Content-Type must be application/json",
            false,
        );
    }
    let Ok(req) = serde_json::from_slice::<AuthSessionRequest>(&body) else {
        remote.limiter.record_failure(client.ip, Instant::now());
        return unauthorized();
    };
    let key: Redacted<String> = req.key;
    match remote
        .verify_raw_key(key.expose_secret(), client.ip, &state.service)
        .await
    {
        Ok((id8, scope)) => {
            let previous = extract_session_cookie(&headers, &remote.cfg.cookie_name);
            let created = remote.unless_revoked(&id8, || {
                remote
                    .sessions
                    .create(&id8, scope, previous, Instant::now())
            });
            let Some(created) = created else {
                return unauthorized();
            };
            let Ok((sid, csrf)) = created else {
                return ApiError::internal("session creation failed").into_response();
            };
            let mut resp = Json(AuthSessionResponse {
                scope,
                csrf: Redacted::new(csrf),
                expires_in: sessions::IDLE_TIMEOUT.as_secs(),
            })
            .into_response();
            let cookie = cookie_header_value(&remote.cfg.cookie_name, &sid, false);
            if let Ok(v) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().append(SET_COOKIE, v);
            }
            secure_headers(resp)
        }
        Err(e) => auth_error_response(e),
    }
}

/// `GET /v1/auth/session` — who am I (no secrets).
pub(crate) async fn handle_session_info(
    Extension(id): Extension<RemoteIdentity>,
) -> Json<AuthSessionInfo> {
    Json(AuthSessionInfo {
        scope: id.scope,
        expires_in: id.session_expires_in.map_or(0, |d| d.as_secs()),
    })
}

/// `DELETE /v1/auth/session` — logout (destroys the server-side session, expires the cookie).
pub(crate) async fn handle_logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let mut resp = StatusCode::NO_CONTENT.into_response();
    let Some(remote) = &state.remote else {
        return resp;
    };
    let name = &remote.cfg.cookie_name;
    if let Some(sid) = extract_session_cookie(&headers, name) {
        remote.sessions.remove(sid);
    }
    if let Ok(v) = HeaderValue::from_str(&cookie_header_value(name, "", true)) {
        resp.headers_mut().append(SET_COOKIE, v);
    }
    resp
}

/// Serves the remote router on `listener` until `shutdown` is cancelled.
pub async fn serve_remote(
    listener: RemoteListener,
    service: Arc<dyn DaemonService>,
    remote: Arc<RemoteState>,
    shutdown: CancellationToken,
) -> Result<(), IpcError> {
    // The remote router never consults the local file token; a fresh random one keeps AppState total.
    let router =
        crate::server::build_remote_router(service, BearerToken::generate()?, Arc::clone(&remote));
    let res = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PeerAddr>(),
    )
    .with_graceful_shutdown(shutdown.cancelled_owned())
    .await
    .map_err(IpcError::Io);
    remote.shutdown();
    res
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod cookie_tests {
    use super::sessions::COOKIE_NAME;
    use super::*;

    fn session_cookie(headers: &HeaderMap) -> Option<&str> {
        extract_session_cookie(headers, COOKIE_NAME)
    }

    fn headers(fields: &[&str]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for f in fields {
            h.append(COOKIE, HeaderValue::from_str(f).unwrap());
        }
        h
    }

    #[test]
    fn single_cookie_field_is_read() {
        let h = headers(&[&format!("a=1; {COOKIE_NAME}=sid1; b=2")]);
        assert_eq!(session_cookie(&h), Some("sid1"));
        assert_eq!(session_cookie(&HeaderMap::new()), None);
    }

    #[test]
    fn daemons_with_other_suffixes_do_not_see_each_others_cookie() {
        let name = |suffix| config::session_cookie_name(suffix).unwrap();
        let (plain, a, b) = (name(None), name(Some("a")), name(Some("b")));
        let h = headers(&[&format!("{plain}=sid0; {a}=sid1; {b}=sid2")]);
        assert_eq!(extract_session_cookie(&h, &plain), Some("sid0"));
        assert_eq!(extract_session_cookie(&h, &a), Some("sid1"));
        assert_eq!(extract_session_cookie(&h, &b), Some("sid2"));
        assert_eq!(extract_session_cookie(&h, &name(Some("c"))), None);
    }

    #[test]
    fn http2_split_cookie_fields_are_all_considered() {
        // RFC 9113 §8.2.3: the session cookie may live in any of several `cookie` fields.
        let h = headers(&["theme=dark", &format!("{COOKIE_NAME}=sid2"), "lang=en"]);
        assert_eq!(session_cookie(&h), Some("sid2"));
        // The same cookie repeated with the same value is harmless ...
        let same = headers(&[
            &format!("{COOKIE_NAME}=sid3"),
            &format!("x=1; {COOKIE_NAME}=sid3"),
        ]);
        assert_eq!(session_cookie(&same), Some("sid3"));
        // ... but two different session ids are ambiguous and fail closed.
        let conflict = headers(&[&format!("{COOKIE_NAME}=aaa"), &format!("{COOKIE_NAME}=bbb")]);
        assert_eq!(session_cookie(&conflict), None);
    }

    #[test]
    fn combined_size_cap_and_control_chars_are_rejected() {
        let half = "a=".to_owned() + &"x".repeat(4090);
        let ok = headers(&[&half, &half, &format!("{COOKIE_NAME}=sid")]);
        assert_eq!(
            session_cookie(&ok),
            None,
            "over 8192 combined bytes must be refused"
        );
        let small = headers(&["a=", &format!("{COOKIE_NAME}=sid")]);
        assert_eq!(session_cookie(&small), Some("sid"));

        // (`HeaderValue` itself already refuses control bytes; `to_str` refuses obs-text / non-UTF-8.)
        let mut non_utf8 = HeaderMap::new();
        non_utf8.append(
            COOKIE,
            HeaderValue::from_bytes(&[b'a', b'=', 0xff]).unwrap(),
        );
        non_utf8.append(
            COOKIE,
            HeaderValue::from_str(&format!("{COOKIE_NAME}=sid")).unwrap(),
        );
        assert_eq!(session_cookie(&non_utf8), None);
    }
}
