use std::path::Path;
#[cfg(windows)]
use std::time::{Duration, Instant};

use bytes::Bytes;
use dm_platform::AppDirs;
use dm_protocol::ErrorEnvelope;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadStatsResponse, EnqueueRequest,
    EnqueueResponse, FilePresence, HealthResponse, ListDownloadsResponse, ListFilter,
    RefreshRequest, RefreshResponse, RelinkRequest, RelinkResponse, ResumeRequest, RoutingRuleSpec,
    SearchResponse, SettingsPatch, SettingsView, ShutdownRequest, VerifyRequest, VerifyResponse,
};
use futures_util::StreamExt as _;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use http::{Method, Request, StatusCode};
use http_body_util::{BodyExt as _, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use crate::endpoint::IpcEndpoint;
use crate::error::IpcError;
#[cfg(feature = "remote-client")]
use crate::remote_client::{RemoteTarget, validate_token};
#[cfg(feature = "remote-client")]
use crate::remote_tls::TlsPolicy;

/// Budget for one remote HTTP request/response exchange after the TLS session is up. A server that
/// stalls after the handshake fails cleanly instead of hanging `downdeck`. The WSS event stream is
/// long-lived by design and is never bounded by this.
#[cfg(feature = "remote-client")]
const REMOTE_RPC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Largest HTTP response body the client buffers (a hostile or buggy server cannot exhaust memory).
const MAX_RESPONSE_BYTES: usize = 32 * 1024 * 1024;

/// Object-safe duplex byte stream: a local pipe/socket or a remote TLS session.
trait IoStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> IoStream for T {}
type BoxedIo = Box<dyn IoStream>;

/// Closed allowlist validator for sidecar names before constructing IPC URL paths.
fn validate_sidecar_name(name: &str) -> Result<&str, IpcError> {
    match name {
        "yt-dlp" | "ffmpeg" | "7z" | "unrar" | "deno" | "node" => Ok(name),
        _ => Err(IpcError::Protocol(
            "invalid sidecar name (expected yt-dlp, deno, node, ffmpeg, 7z, or unrar)".to_owned(),
        )),
    }
}

/// Closed allowlist validator for the vault secret kinds before constructing IPC URL paths.
fn validate_vault_kind(kind: &str) -> Result<&str, IpcError> {
    match kind {
        "virustotal_api_key" | "webhook" | "archive_password" | "s3_access_key"
        | "s3_secret_key" | "hf_token" | "github_token" | "ssh_private_key" | "ssh_passphrase"
        | "sftp_password" | "ftp_password" | "proxy_password" | "site_login" => Ok(kind),
        _ => Err(IpcError::Protocol(format!("invalid vault kind `{kind}`"))),
    }
}

/// Rejects empty values, traversal sequences, separators, query/fragment delimiters, or control
/// characters before interpolating a resource ID into an IPC URL path.
fn validate_path_segment_id(id: &str) -> Result<&str, IpcError> {
    if id.is_empty()
        || id == "."
        || id == ".."
        || id.contains("..")
        || id.chars().any(|c| {
            matches!(c, '/' | '\\' | '?' | '#' | '%') || c.is_control() || c.is_whitespace()
        })
    {
        return Err(IpcError::Protocol(
            "invalid download id path segment".to_owned(),
        ));
    }
    Ok(id)
}

#[cfg(windows)]
const ERROR_PIPE_BUSY: i32 = 231;

/// Zero-`reqwest`, zero-`axum` HTTP + WebSocket client for the daemon API: local OS-secured
/// IPC (Unix Domain Sockets / Windows Named Pipes), or - with the `remote-client` feature -
/// HTTPS + WSS to a remote `downdeck-daemon --listen-remote` ([`IpcClient::connect_remote`]).
#[derive(Clone)]
pub struct IpcClient {
    transport: Transport,
    token: String,
}

#[derive(Clone)]
enum Transport {
    Local(IpcEndpoint),
    #[cfg(feature = "remote-client")]
    Remote(RemoteTarget),
}

impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(ep) => f.debug_tuple("Local").field(ep).finish(),
            #[cfg(feature = "remote-client")]
            Self::Remote(t) => f.debug_tuple("Remote").field(t).finish(),
        }
    }
}

impl std::fmt::Debug for IpcClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IpcClient")
            .field("transport", &self.transport)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Deserialize)]
struct BulkActionResponse {
    affected: u32,
}

/// Live WebSocket event stream returned by [`IpcClient::subscribe_events`].
pub struct EventStream {
    inner: tokio_tungstenite::WebSocketStream<BoxedIo>,
}

impl EventStream {
    /// Reads the next typed [`DownloadEvent`] from `/v1/events`, returning
    /// `Ok(None)` cleanly on server shutdown / close frame.
    pub async fn next_event(&mut self) -> Result<Option<DownloadEvent>, IpcError> {
        loop {
            match self.inner.next().await {
                None | Some(Ok(Message::Close(_))) => return Ok(None),
                Some(Ok(Message::Text(text))) => {
                    let evt: DownloadEvent =
                        serde_json::from_str(text.as_str()).map_err(|err| {
                            IpcError::Protocol(format!("invalid event JSON frame: {err}"))
                        })?;
                    return Ok(Some(evt));
                }
                Some(Ok(
                    Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_),
                )) => {}
                Some(Err(err)) => {
                    return Err(IpcError::Protocol(format!("WebSocket stream error: {err}")));
                }
            }
        }
    }
}

#[cfg(windows)]
type LocalIpcStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(unix)]
type LocalIpcStream = tokio::net::UnixStream;

impl IpcClient {
    /// Creates an [`IpcClient`] from an explicit endpoint and bearer token.
    pub fn new(endpoint: IpcEndpoint, token: impl Into<String>) -> Self {
        Self {
            transport: Transport::Local(endpoint),
            token: token.into(),
        }
    }

    /// Checks that `base_url` is an acceptable remote URL (`https://host[:port]`, optionally with
    /// the daemon's base path; no userinfo, query or fragment) without building a client or opening a socket.
    #[cfg(feature = "remote-client")]
    pub fn validate_remote_url(base_url: &str) -> Result<(), IpcError> {
        crate::remote_client::parse_base_url(base_url).map(|_| ())
    }

    /// Creates a client for a remote `downdeck-daemon --listen-remote` over HTTPS + WSS.
    ///
    /// Everything is validated here, **before any socket is opened**: `base_url` must be
    /// `https://host[:port]`, optionally with the daemon's base path (plaintext `http://`,
    /// userinfo, any other path, query and fragment are refused), and `bearer_token` must be 1..=256 bytes of visible ASCII. Each request then dials
    /// its own TLS session (like the local transport), trusting the server according to
    /// `tls_policy`: the platform trust store, or one pinned leaf certificate. There is no policy
    /// that disables verification.
    #[cfg(feature = "remote-client")]
    pub fn connect_remote(
        base_url: &str,
        bearer_token: dm_protocol::Redacted<String>,
        tls_policy: TlsPolicy,
    ) -> Result<Self, IpcError> {
        validate_token(&bearer_token)?;
        let target = RemoteTarget::new(base_url, &tls_policy)?;
        Ok(Self {
            transport: Transport::Remote(target),
            token: bearer_token.into_inner(),
        })
    }

    /// Resolves endpoint & reads the current session bearer token from [`AppDirs`].
    pub fn from_app_dirs(dirs: &AppDirs) -> Result<Self, IpcError> {
        let endpoint = IpcEndpoint::from_app_dirs(dirs)?;
        let token_path = IpcEndpoint::token_path(dirs);
        Self::from_endpoint_and_token_file(endpoint, &token_path)
    }

    pub fn from_endpoint_and_token_file(
        endpoint: IpcEndpoint,
        token_path: &Path,
    ) -> Result<Self, IpcError> {
        let raw = std::fs::read_to_string(token_path).map_err(|err| {
            IpcError::DaemonUnavailable(format!(
                "cannot read daemon token `{}`: {err}",
                token_path.display()
            ))
        })?;
        let token = raw.trim().to_owned();
        if token.is_empty() {
            return Err(IpcError::Unauthorized("empty daemon token file".to_owned()));
        }
        Ok(Self {
            transport: Transport::Local(endpoint),
            token,
        })
    }

    /// The local IPC endpoint, or `None` for a remote (HTTPS) client.
    pub const fn endpoint(&self) -> Option<&IpcEndpoint> {
        match &self.transport {
            Transport::Local(ep) => Some(ep),
            #[cfg(feature = "remote-client")]
            Transport::Remote(_) => None,
        }
    }

    /// `Host` header value for this transport.
    fn host_header(&self) -> &str {
        match &self.transport {
            Transport::Local(_) => "localhost",
            #[cfg(feature = "remote-client")]
            Transport::Remote(t) => t.authority(),
        }
    }

    /// The path to send for an API path: the remote daemon may have a base path.
    fn request_path<'a>(&self, path_and_query: &'a str) -> std::borrow::Cow<'a, str> {
        match &self.transport {
            Transport::Local(_) => path_and_query.into(),
            #[cfg(feature = "remote-client")]
            Transport::Remote(t) => t.request_path(path_and_query).into(),
        }
    }

    /// Opens the byte stream of this transport (local pipe/socket, or TCP + verified TLS).
    async fn connect_io(&self) -> Result<BoxedIo, IpcError> {
        match &self.transport {
            Transport::Local(ep) => Ok(Box::new(Self::connect_local(ep).await?)),
            #[cfg(feature = "remote-client")]
            Transport::Remote(target) => Ok(Box::new(target.connect().await?)),
        }
    }

    /// Opens a raw local IPC stream with bounded retry on Windows `ERROR_PIPE_BUSY`.
    async fn connect_local(endpoint: &IpcEndpoint) -> Result<LocalIpcStream, IpcError> {
        match endpoint {
            #[cfg(windows)]
            IpcEndpoint::NamedPipe(pipe_name) => {
                use tokio::net::windows::named_pipe::ClientOptions;

                let deadline = Instant::now() + Duration::from_millis(1500);
                let mut delay_ms: u64 = 5;
                loop {
                    match ClientOptions::new().open(pipe_name) {
                        // Before the token is sent: the name may belong to another user.
                        Ok(client) => match dm_platform::is_owned_by_current_user(&client) {
                            Ok(true) => return Ok(client),
                            Ok(false) => {
                                return Err(IpcError::DaemonUnavailable(format!(
                                    "named pipe `{pipe_name}` belongs to another user"
                                )));
                            }
                            Err(err) => {
                                return Err(IpcError::DaemonUnavailable(format!(
                                    "cannot tell who owns named pipe `{pipe_name}`: {err}"
                                )));
                            }
                        },
                        Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                            if Instant::now() >= deadline {
                                return Err(IpcError::DaemonUnavailable(format!(
                                    "named pipe `{pipe_name}` stayed busy past 1500 ms"
                                )));
                            }
                            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                            delay_ms = (delay_ms * 2).min(50);
                        }
                        Err(err) => {
                            return Err(IpcError::DaemonUnavailable(format!(
                                "failed to open named pipe `{pipe_name}`: {err}"
                            )));
                        }
                    }
                }
            }
            #[cfg(unix)]
            IpcEndpoint::UnixSocket(sock_path) => tokio::net::UnixStream::connect(sock_path)
                .await
                .map_err(|err| {
                    IpcError::DaemonUnavailable(format!(
                        "failed to connect to UDS `{}`: {err}",
                        sock_path.display()
                    ))
                }),
        }
    }

    /// Sends a raw HTTP/1.1 request over the local IPC transport with custom headers
    /// (useful for negative security tests such as injecting `Origin` or oversized bodies).
    pub async fn send_raw(
        &self,
        method: Method,
        path_and_query: &str,
        body: Bytes,
        extra_headers: &[(&str, &str)],
        include_auth: bool,
    ) -> Result<(StatusCode, Bytes), IpcError> {
        let stream = self.connect_io().await?;
        let path = self.request_path(path_and_query);
        let exchange = send_http1_over_stream(
            stream,
            self.host_header(),
            method,
            &path,
            body,
            if include_auth {
                Some(self.token.as_str())
            } else {
                None
            },
            extra_headers,
        );
        match &self.transport {
            Transport::Local(_) => exchange.await,
            #[cfg(feature = "remote-client")]
            Transport::Remote(_) => tokio::time::timeout(REMOTE_RPC_TIMEOUT, exchange)
                .await
                .map_err(|_| {
                    IpcError::Protocol(format!(
                        "the remote server did not answer within {}s",
                        REMOTE_RPC_TIMEOUT.as_secs()
                    ))
                })?,
        }
    }

    async fn request_json<Req, Resp>(
        &self,
        method: Method,
        path_and_query: &str,
        payload: Option<&Req>,
    ) -> Result<Resp, IpcError>
    where
        Req: Serialize,
        Resp: DeserializeOwned,
    {
        let (body, extra): (Bytes, &[(&str, &str)]) = match payload {
            Some(v) => {
                let encoded = serde_json::to_vec(v)
                    .map_err(|err| IpcError::Protocol(format!("JSON encode error: {err}")))?;
                (
                    Bytes::from(encoded),
                    &[("content-type", "application/json")],
                )
            }
            None => (Bytes::new(), &[]),
        };
        let (status, resp_bytes) = self
            .send_raw(method, path_and_query, body, extra, true)
            .await?;
        if !status.is_success() {
            return Err(decode_api_error(status, &resp_bytes));
        }
        serde_json::from_slice(&resp_bytes)
            .map_err(|err| IpcError::Protocol(format!("JSON decode error: {err}")))
    }

    async fn request_empty<Req>(
        &self,
        method: Method,
        path_and_query: &str,
        payload: Option<&Req>,
    ) -> Result<(), IpcError>
    where
        Req: Serialize,
    {
        let (body, extra): (Bytes, &[(&str, &str)]) = match payload {
            Some(v) => {
                let encoded = serde_json::to_vec(v)
                    .map_err(|err| IpcError::Protocol(format!("JSON encode error: {err}")))?;
                (
                    Bytes::from(encoded),
                    &[("content-type", "application/json")],
                )
            }
            None => (Bytes::new(), &[]),
        };
        let (status, resp_bytes) = self
            .send_raw(method, path_and_query, body, extra, true)
            .await?;
        if !status.is_success() {
            return Err(decode_api_error(status, &resp_bytes));
        }
        Ok(())
    }

    pub async fn health(&self) -> Result<HealthResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/health", None)
            .await
    }

    pub async fn stats(&self) -> Result<DownloadStatsResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/stats", None)
            .await
    }

    pub async fn shutdown(&self, req: ShutdownRequest) -> Result<(), IpcError> {
        self.request_empty(Method::POST, "/v1/daemon/shutdown", Some(&req))
            .await
    }

    pub async fn enqueue(&self, req: &EnqueueRequest) -> Result<EnqueueResponse, IpcError> {
        self.request_json(Method::POST, "/v1/downloads", Some(req))
            .await
    }

    pub async fn list_downloads(
        &self,
        filter: &ListFilter,
        limit: Option<u32>,
        cursor: Option<&str>,
    ) -> Result<ListDownloadsResponse, IpcError> {
        let mut url = url::Url::parse("http://localhost/v1/downloads")
            .map_err(|e| IpcError::Protocol(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            if !filter.states.is_empty() {
                let names: Vec<String> = filter.states.iter().map(|s| format!("{s:?}")).collect();
                pairs.append_pair("state", &names.join(","));
            }
            if let Some(cat) = &filter.category {
                pairs.append_pair("category", cat);
            }
            if let Some(bytes) = filter.min_bytes {
                pairs.append_pair("min_bytes", &bytes.to_string());
            }
            if let Some(since) = filter.created_after_ms {
                pairs.append_pair("created_after_ms", &since.to_string());
            }
            if let Some(lim) = limit {
                pairs.append_pair("limit", &lim.to_string());
            }
            if let Some(cur) = cursor {
                pairs.append_pair("cursor", cur);
            }
        }
        let pq = match url.query() {
            Some(q) if !q.is_empty() => format!("{}?{q}", url.path()),
            _ => url.path().to_owned(),
        };
        self.request_json::<(), _>(Method::GET, &pq, None).await
    }

    pub async fn get_download(&self, id: &str) -> Result<DownloadDetail, IpcError> {
        self.request_json::<(), _>(Method::GET, &format!("/v1/downloads/{id}"), None)
            .await
    }

    /// `GET /v1/downloads/{id}/diagnostics`: the main reason why a download is slow.
    pub async fn diagnose(
        &self,
        id: &str,
    ) -> Result<dm_protocol::v1::DownloadDiagnostics, IpcError> {
        let id = validate_path_segment_id(id)?;
        let path = format!("/v1/downloads/{id}/diagnostics");
        self.request_json::<(), _>(Method::GET, &path, None).await
    }

    /// `GET /v1/folders/recent`: where downloads were saved last, newest first.
    pub async fn recent_folders(&self) -> Result<Vec<String>, IpcError> {
        self.request_json::<(), dm_protocol::v1::RecentFoldersResponse>(
            Method::GET,
            "/v1/folders/recent",
            None,
        )
        .await
        .map(|response| response.folders)
    }

    /// `GET /v1/downloads/{id}/peers`: swarm view. Remote callers receive `peers: []` and
    /// `peers_redacted: true` (addresses are served over local IPC only).
    pub async fn download_peers(
        &self,
        id: &str,
    ) -> Result<dm_protocol::v1::DownloadPeersResponse, IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_json::<(), _>(Method::GET, &format!("/v1/downloads/{id}/peers"), None)
            .await
    }

    pub async fn pause(&self, id: &str) -> Result<(), IpcError> {
        self.request_empty::<()>(Method::POST, &format!("/v1/downloads/{id}/pause"), None)
            .await
    }

    pub async fn pause_all(&self) -> Result<u32, IpcError> {
        let resp: BulkActionResponse = self
            .request_json::<(), _>(Method::POST, "/v1/downloads/pause-all", None)
            .await?;
        Ok(resp.affected)
    }

    pub async fn resume(&self, id: &str, req: ResumeRequest) -> Result<(), IpcError> {
        self.request_empty(
            Method::POST,
            &format!("/v1/downloads/{id}/resume"),
            Some(&req),
        )
        .await
    }

    pub async fn resume_all(&self, restart_from_zero: bool) -> Result<u32, IpcError> {
        let resp: BulkActionResponse = self
            .request_json(
                Method::POST,
                "/v1/downloads/resume-all",
                Some(&ResumeRequest {
                    restart_from_zero,
                    ..ResumeRequest::default()
                }),
            )
            .await?;
        Ok(resp.affected)
    }

    pub async fn cancel(&self, id: &str, req: CancelRequest) -> Result<(), IpcError> {
        self.request_empty(
            Method::POST,
            &format!("/v1/downloads/{id}/cancel"),
            Some(&req),
        )
        .await
    }

    pub async fn delete_download(&self, id: &str, delete_file: bool) -> Result<(), IpcError> {
        let pq = if delete_file {
            format!("/v1/downloads/{id}?delete_file=true")
        } else {
            format!("/v1/downloads/{id}")
        };
        self.request_empty::<()>(Method::DELETE, &pq, None).await
    }

    /// Removes a download, and its files go to the recycle bin. Status `422` says that there is
    /// none that can take them; then nothing has changed.
    pub async fn trash_download(&self, id: &str) -> Result<(), IpcError> {
        // Without `delete_file`: a daemon that does not know `trash` must not delete for good.
        let pq = format!("/v1/downloads/{id}?trash=true");
        self.request_empty::<()>(Method::DELETE, &pq, None).await
    }

    pub async fn refresh(
        &self,
        id: &str,
        req: &RefreshRequest,
    ) -> Result<RefreshResponse, IpcError> {
        self.request_json(
            Method::POST,
            &format!("/v1/downloads/{id}/refresh"),
            Some(req),
        )
        .await
    }

    pub async fn relink(&self, id: &str, req: &RelinkRequest) -> Result<RelinkResponse, IpcError> {
        self.request_json(
            Method::POST,
            &format!("/v1/downloads/{id}/relink"),
            Some(req),
        )
        .await
    }

    pub async fn verify(&self, id: &str, req: &VerifyRequest) -> Result<VerifyResponse, IpcError> {
        self.request_json(
            Method::POST,
            &format!("/v1/downloads/{id}/verify"),
            Some(req),
        )
        .await
    }

    pub async fn search_history(
        &self,
        query: &str,
        presence: Option<FilePresence>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<SearchResponse, IpcError> {
        let mut url = url::Url::parse("http://localhost/v1/history/search")
            .map_err(|e| IpcError::Protocol(e.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", query);
            if let Some(p) = presence {
                pairs.append_pair("presence", &format!("{p:?}"));
            }
            if let Some(lim) = limit {
                pairs.append_pair("limit", &lim.to_string());
            }
            if let Some(off) = offset {
                pairs.append_pair("offset", &off.to_string());
            }
        }
        let pq = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        self.request_json::<(), _>(Method::GET, &pq, None).await
    }

    pub async fn get_settings(&self) -> Result<SettingsView, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/settings", None)
            .await
    }

    pub async fn update_settings(&self, patch: &SettingsPatch) -> Result<SettingsView, IpcError> {
        self.request_json(Method::PUT, "/v1/settings", Some(patch))
            .await
    }

    pub async fn list_rules(&self) -> Result<Vec<RoutingRuleSpec>, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/rules", None)
            .await
    }

    pub async fn create_rule(&self, rule: &RoutingRuleSpec) -> Result<RoutingRuleSpec, IpcError> {
        self.request_json(Method::POST, "/v1/rules", Some(rule))
            .await
    }

    pub async fn update_rule(
        &self,
        id: &str,
        rule: &RoutingRuleSpec,
    ) -> Result<RoutingRuleSpec, IpcError> {
        self.request_json(Method::PUT, &format!("/v1/rules/{id}"), Some(rule))
            .await
    }

    pub async fn delete_rule(&self, id: &str) -> Result<(), IpcError> {
        self.request_empty::<()>(Method::DELETE, &format!("/v1/rules/{id}"), None)
            .await
    }

    pub async fn test_rule(
        &self,
        req: &dm_protocol::v1::RuleTestRequest,
    ) -> Result<dm_protocol::v1::RuleTestResponse, IpcError> {
        self.request_json(Method::POST, "/v1/rules/test", Some(req))
            .await
    }

    pub async fn get_schedule(&self) -> Result<dm_protocol::v1::ScheduleConfig, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/schedule", None)
            .await
    }

    pub async fn update_schedule(
        &self,
        schedule: &dm_protocol::v1::ScheduleConfig,
    ) -> Result<dm_protocol::v1::ScheduleConfig, IpcError> {
        self.request_json(Method::PUT, "/v1/schedule", Some(schedule))
            .await
    }

    pub async fn list_sidecars(&self) -> Result<Vec<dm_protocol::v1::SidecarStatusDto>, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/sidecars", None)
            .await
    }

    pub async fn install_sidecar(
        &self,
        name: &str,
        req: &dm_protocol::v1::SidecarInstallRequest,
    ) -> Result<dm_protocol::v1::SidecarStatusDto, IpcError> {
        let name = validate_sidecar_name(name)?;
        self.request_json(
            Method::POST,
            &format!("/v1/sidecars/{name}/install"),
            Some(req),
        )
        .await
    }

    pub async fn approve_sidecar_path(
        &self,
        name: &str,
        req: &dm_protocol::v1::SidecarApprovePathRequest,
    ) -> Result<dm_protocol::v1::SidecarStatusDto, IpcError> {
        let name = validate_sidecar_name(name)?;
        self.request_json(
            Method::POST,
            &format!("/v1/sidecars/{name}/approve-path"),
            Some(req),
        )
        .await
    }

    /// Asks for the latest release of `yt-dlp` or Deno. Installs nothing.
    pub async fn check_sidecar_update(
        &self,
        name: &str,
    ) -> Result<dm_protocol::v1::SidecarUpdateDto, IpcError> {
        // Downdeck itself can be looked up like its helpers, but not installed or rolled back.
        let name = match name {
            "downdeck" => name,
            _ => validate_sidecar_name(name)?,
        };
        self.request_json::<(), _>(
            Method::POST,
            &format!("/v1/sidecars/{name}/check-update"),
            None,
        )
        .await
    }

    /// Returns to the version before the last install.
    pub async fn rollback_sidecar(
        &self,
        name: &str,
    ) -> Result<dm_protocol::v1::SidecarStatusDto, IpcError> {
        let name = validate_sidecar_name(name)?;
        self.request_json::<(), _>(Method::POST, &format!("/v1/sidecars/{name}/rollback"), None)
            .await
    }

    pub async fn remove_sidecar(&self, name: &str) -> Result<(), IpcError> {
        let name = validate_sidecar_name(name)?;
        self.request_empty::<()>(Method::DELETE, &format!("/v1/sidecars/{name}"), None)
            .await
    }

    pub async fn inspect_media(
        &self,
        req: &dm_protocol::v1::MediaInspectRequest,
    ) -> Result<dm_protocol::v1::MediaInspectResponse, IpcError> {
        self.request_json(Method::POST, "/v1/media/inspect", Some(req))
            .await
    }

    pub async fn enqueue_media(
        &self,
        req: &dm_protocol::v1::MediaEnqueueRequest,
    ) -> Result<EnqueueResponse, IpcError> {
        self.request_json(Method::POST, "/v1/media/enqueue", Some(req))
            .await
    }

    pub async fn inspect_stream(
        &self,
        req: &dm_protocol::v1::StreamInspectRequest,
    ) -> Result<dm_protocol::v1::StreamInspectResponse, IpcError> {
        self.request_json(Method::POST, "/v1/streams/inspect", Some(req))
            .await
    }

    pub async fn enqueue_stream(
        &self,
        req: &dm_protocol::v1::StreamEnqueueRequest,
    ) -> Result<EnqueueResponse, IpcError> {
        self.request_json(Method::POST, "/v1/streams", Some(req))
            .await
    }

    pub async fn extract_download(
        &self,
        id: &str,
        req: &dm_protocol::v1::ExtractDownloadRequest,
    ) -> Result<dm_protocol::v1::ExtractDownloadResponse, IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_json(
            Method::POST,
            &format!("/v1/downloads/{id}/extract"),
            Some(req),
        )
        .await
    }

    pub async fn preview_download(
        &self,
        id: &str,
    ) -> Result<dm_protocol::v1::PreviewDownloadResponse, IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_json::<(), _>(Method::POST, &format!("/v1/downloads/{id}/preview"), None)
            .await
    }

    pub async fn get_postproc_settings(
        &self,
    ) -> Result<dm_protocol::v1::PostProcSettingsView, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/postproc/settings", None)
            .await
    }

    pub async fn update_postproc_settings(
        &self,
        settings: &dm_protocol::v1::PostProcSettingsDto,
    ) -> Result<dm_protocol::v1::PostProcSettingsView, IpcError> {
        self.request_json(Method::PUT, "/v1/postproc/settings", Some(settings))
            .await
    }

    /// `GET /v1/plugins` (local-only).
    pub async fn plugin_list(&self) -> Result<dm_protocol::v1::PluginListResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/plugins", None)
            .await
    }

    /// `POST /v1/plugins/install` (local-only): preview without `approve_sha256`, else install.
    pub async fn plugin_install(
        &self,
        req: &dm_protocol::v1::PluginInstallRequest,
    ) -> Result<dm_protocol::v1::PluginInstallResponse, IpcError> {
        self.request_json(Method::POST, "/v1/plugins/install", Some(req))
            .await
    }

    /// `POST /v1/plugins/{id}/enable|disable` (local-only).
    pub async fn plugin_set_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<dm_protocol::v1::PluginView, IpcError> {
        check_plugin_id(id)?;
        let verb = if enabled { "enable" } else { "disable" };
        self.request_json::<(), _>(Method::POST, &format!("/v1/plugins/{id}/{verb}"), None)
            .await
    }

    /// `POST /v1/plugins/{id}/extract` (local-only).
    pub async fn plugin_extract(
        &self,
        id: &str,
        url: &str,
    ) -> Result<dm_protocol::v1::PluginExtractResponse, IpcError> {
        check_plugin_id(id)?;
        let req = dm_protocol::v1::PluginExtractRequest {
            url: url.to_owned(),
        };
        self.request_json(
            Method::POST,
            &format!("/v1/plugins/{id}/extract"),
            Some(&req),
        )
        .await
    }

    /// `DELETE /v1/plugins/{id}` (local-only).
    pub async fn plugin_remove(&self, id: &str) -> Result<(), IpcError> {
        check_plugin_id(id)?;
        self.request_empty::<()>(Method::DELETE, &format!("/v1/plugins/{id}"), None)
            .await
    }

    /// `POST /v1/remote/keys` (local-only): mints a remote API key; the secret is shown once.
    pub async fn remote_key_create(
        &self,
        req: &dm_protocol::v1::RemoteKeyCreateRequest,
    ) -> Result<dm_protocol::v1::RemoteKeyCreateResponse, IpcError> {
        self.request_json(Method::POST, "/v1/remote/keys", Some(req))
            .await
    }

    /// `GET /v1/remote/keys` (local-only): non-secret key metadata.
    pub async fn remote_key_list(
        &self,
    ) -> Result<dm_protocol::v1::RemoteKeyListResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/remote/keys", None)
            .await
    }

    /// `DELETE /v1/remote/keys/{id8}` (local-only): revokes a key and evicts its sessions.
    pub async fn remote_key_revoke(&self, id8: &str) -> Result<(), IpcError> {
        if id8.len() != 8 || !id8.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(IpcError::Protocol("invalid remote key id8".to_owned()));
        }
        self.request_empty::<()>(Method::DELETE, &format!("/v1/remote/keys/{id8}"), None)
            .await
    }

    /// `GET /v1/remotes` (local-only): saved remote daemons, without their keys.
    pub async fn list_remotes(&self) -> Result<dm_protocol::v1::SavedRemoteListResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/remotes", None)
            .await
    }

    /// `POST /v1/remotes` (local-only): saves a remote daemon and its API key.
    pub async fn add_remote(
        &self,
        req: &dm_protocol::v1::SavedRemoteCreateRequest,
    ) -> Result<dm_protocol::v1::SavedRemoteView, IpcError> {
        self.request_json(Method::POST, "/v1/remotes", Some(req))
            .await
    }

    /// `DELETE /v1/remotes/{id}` (local-only): forgets a remote daemon and its key.
    pub async fn delete_remote(&self, id: &str) -> Result<(), IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_empty::<()>(Method::DELETE, &format!("/v1/remotes/{id}"), None)
            .await
    }

    /// `POST /v1/downloads/{id}/handoff` (local-only): gives a download to a saved remote.
    pub async fn handoff(
        &self,
        id: &str,
        req: &dm_protocol::v1::HandoffRequest,
    ) -> Result<dm_protocol::v1::HandoffResponse, IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_json(
            Method::POST,
            &format!("/v1/downloads/{id}/handoff"),
            Some(req),
        )
        .await
    }

    /// `GET /v1/signing-keys` (local-only): the approved minisign keys.
    pub async fn list_signing_keys(
        &self,
    ) -> Result<dm_protocol::v1::SigningKeyListResponse, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/signing-keys", None)
            .await
    }

    /// `POST /v1/signing-keys` (local-only): approves a minisign key.
    pub async fn add_signing_key(
        &self,
        req: &dm_protocol::v1::SigningKeyCreateRequest,
    ) -> Result<dm_protocol::v1::SigningKeyView, IpcError> {
        self.request_json(Method::POST, "/v1/signing-keys", Some(req))
            .await
    }

    /// `DELETE /v1/signing-keys/{id}` (local-only): withdraws an approval.
    pub async fn delete_signing_key(&self, id: &str) -> Result<(), IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_empty::<()>(Method::DELETE, &format!("/v1/signing-keys/{id}"), None)
            .await
    }

    /// `GET /v1/downloads/{id}/receipt`: the signed receipt of a completed download.
    pub async fn download_receipt(
        &self,
        id: &str,
    ) -> Result<dm_protocol::receipt::Receipt, IpcError> {
        let id = validate_path_segment_id(id)?;
        self.request_json::<(), _>(Method::GET, &format!("/v1/downloads/{id}/receipt"), None)
            .await
    }

    pub async fn vault_set(
        &self,
        kind: &str,
        req: &dm_protocol::v1::VaultWriteRequest,
    ) -> Result<(), IpcError> {
        let kind = validate_vault_kind(kind)?;
        self.request_empty(Method::POST, &format!("/v1/vault/{kind}"), Some(req))
            .await
    }

    pub async fn vault_delete(&self, kind: &str, label: Option<&str>) -> Result<(), IpcError> {
        let kind = validate_vault_kind(kind)?;
        let mut url = url::Url::parse(&format!("http://localhost/v1/vault/{kind}"))
            .map_err(|e| IpcError::Protocol(e.to_string()))?;
        if let Some(l) = label {
            url.query_pairs_mut().append_pair("label", l);
        }
        let pq = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        self.request_empty::<()>(Method::DELETE, &pq, None).await
    }

    pub async fn set_power_action(
        &self,
        req: &dm_protocol::v1::PowerActionRequest,
    ) -> Result<dm_protocol::v1::PowerActionResponse, IpcError> {
        self.request_json(Method::POST, "/v1/power-action", Some(req))
            .await
    }

    pub async fn enqueue_metalink(
        &self,
        req: &dm_protocol::v1::MetalinkEnqueueRequest,
    ) -> Result<EnqueueResponse, IpcError> {
        self.request_json(Method::POST, "/v1/protocols/metalink", Some(req))
            .await
    }

    pub async fn enqueue_torrent(
        &self,
        req: &dm_protocol::v1::TorrentEnqueueRequest,
    ) -> Result<EnqueueResponse, IpcError> {
        self.request_json(Method::POST, "/v1/protocols/torrent", Some(req))
            .await
    }

    pub async fn approve_sftp_host_key(
        &self,
        req: &dm_protocol::v1::SftpApproveHostKeyRequest,
    ) -> Result<dm_protocol::v1::SftpApproveHostKeyResponse, IpcError> {
        self.request_json(Method::POST, "/v1/sftp/approve-host-key", Some(req))
            .await
    }

    pub async fn get_network_settings(
        &self,
    ) -> Result<dm_protocol::v1::NetworkSettingsDto, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/network/settings", None)
            .await
    }

    pub async fn update_network_settings(
        &self,
        settings: &dm_protocol::v1::NetworkSettingsDto,
    ) -> Result<dm_protocol::v1::NetworkSettingsDto, IpcError> {
        self.request_json(Method::PUT, "/v1/network/settings", Some(settings))
            .await
    }

    pub async fn list_network_interfaces(
        &self,
    ) -> Result<Vec<dm_protocol::v1::NetworkInterfaceDto>, IpcError> {
        self.request_json::<(), _>(Method::GET, "/v1/network/interfaces", None)
            .await
    }

    /// Performs a raw HTTP request returning `(status, body)` — useful for security tests.
    pub async fn raw_request(
        &self,
        method: Method,
        path_and_query: &str,
        body: Bytes,
    ) -> Result<(StatusCode, Bytes), IpcError> {
        self.send_raw(method, path_and_query, body, &[], true).await
    }

    /// Connects to the `/v1/events` WebSocket over the same transport as the HTTP methods: the
    /// OS-secured UDS / Windows Named Pipe, or - for a remote client - WSS over the very same
    /// verified TLS configuration. Uses `tokio-tungstenite::client_async`.
    pub async fn subscribe_events(
        &self,
        interval_ms: Option<u64>,
    ) -> Result<EventStream, IpcError> {
        let stream = self.connect_io().await?;
        let path = match interval_ms {
            Some(ms) => format!("/v1/events?interval_ms={ms}"),
            None => "/v1/events".to_owned(),
        };
        let uri = match &self.transport {
            Transport::Local(_) => format!("ws://localhost{path}"),
            #[cfg(feature = "remote-client")]
            Transport::Remote(target) => target.wss_uri(&path),
        };
        let mut req = uri
            .into_client_request()
            .map_err(|err| IpcError::Protocol(format!("invalid WS request: {err}")))?;
        let auth_val = format!("Bearer {}", self.token)
            .parse()
            .map_err(|err| IpcError::Protocol(format!("invalid auth header: {err}")))?;
        req.headers_mut().insert(AUTHORIZATION, auth_val);

        let (ws_stream, _resp) = tokio_tungstenite::client_async(req, stream)
            .await
            .map_err(|err| IpcError::Protocol(format!("WS handshake failed: {err}")))?;
        Ok(EventStream { inner: ws_stream })
    }
}

async fn send_http1_over_stream<S>(
    stream: S,
    host: &str,
    method: Method,
    path_and_query: &str,
    body: Bytes,
    bearer_token: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Result<(StatusCode, Bytes), IpcError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let io = TokioIo::new(stream);
    let (mut sender, conn) = http1::handshake(io)
        .await
        .map_err(|err| IpcError::Protocol(format!("HTTP/1.1 handshake failed: {err}")))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut builder = Request::builder()
        .method(method)
        .uri(path_and_query)
        .header(HOST, host);

    if let Some(tok) = bearer_token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }
    let mut has_ct = false;
    for &(k, v) in extra_headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_ct = true;
        }
        builder = builder.header(k, v);
    }
    if !body.is_empty() && !has_ct {
        builder = builder.header(CONTENT_TYPE, "application/json");
    }

    let req = builder
        .body(Full::new(body))
        .map_err(|err| IpcError::Protocol(format!("failed building HTTP request: {err}")))?;

    let resp = sender
        .send_request(req)
        .await
        .map_err(|err| IpcError::Protocol(format!("IPC HTTP request failed: {err}")))?;

    let status = resp.status();
    let collected = http_body_util::Limited::new(resp.into_body(), MAX_RESPONSE_BYTES)
        .collect()
        .await
        .map_err(|err| IpcError::Protocol(format!("IPC HTTP response read failed: {err}")))?;
    Ok((status, collected.to_bytes()))
}

fn decode_api_error(status: StatusCode, body: &Bytes) -> IpcError {
    if let Ok(env) = serde_json::from_slice::<ErrorEnvelope>(body) {
        return IpcError::from_api_envelope(status.as_u16(), env);
    }
    let msg = String::from_utf8_lossy(body).trim().to_owned();
    let fallback = if msg.is_empty() {
        status.canonical_reason().unwrap_or("HTTP error").to_owned()
    } else {
        msg
    };
    if status == StatusCode::UNAUTHORIZED {
        IpcError::Unauthorized(fallback)
    } else if status == StatusCode::PAYLOAD_TOO_LARGE {
        IpcError::Api {
            status: status.as_u16(),
            code: dm_protocol::ErrorCode::PayloadTooLarge,
            message: fallback,
            retryable: false,
        }
    } else {
        IpcError::Api {
            status: status.as_u16(),
            code: dm_protocol::ErrorCode::InternalError,
            message: fallback,
            retryable: false,
        }
    }
}

/// Refuses ids that could escape the `/v1/plugins/{id}` path segment.
fn check_plugin_id(id: &str) -> Result<(), IpcError> {
    if (2..=64).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        && !id.contains("..")
    {
        Ok(())
    } else {
        Err(IpcError::Protocol("invalid plugin id".to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::{validate_path_segment_id, validate_sidecar_name, validate_vault_kind};

    #[test]
    fn allowlists_reject_path_traversal_and_unknown_values() {
        for ok in ["yt-dlp", "deno", "node", "ffmpeg", "7z", "unrar"] {
            assert_eq!(validate_sidecar_name(ok).ok(), Some(ok));
        }
        for bad in [
            "",
            "../ffmpeg",
            "ffmpeg/install",
            "yt-dlp\n",
            "bash",
            "sevenzip",
            "YT-DLP",
        ] {
            assert!(
                validate_sidecar_name(bad).is_err(),
                "expected err for {bad:?}"
            );
        }

        for ok in [
            "virustotal_api_key",
            "webhook",
            "archive_password",
            "s3_access_key",
            "s3_secret_key",
            "hf_token",
            "github_token",
            "ssh_private_key",
            "ssh_passphrase",
            "sftp_password",
            "ftp_password",
        ] {
            assert_eq!(validate_vault_kind(ok).ok(), Some(ok));
        }
        for bad in [
            "",
            "../vault",
            "webhook/foo",
            "virustotal",
            "token",
            "WEBHOOK",
        ] {
            assert!(
                validate_vault_kind(bad).is_err(),
                "expected err for {bad:?}"
            );
        }

        assert!(validate_path_segment_id("0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "../secret",
            "abc/def",
            "abc\\def",
            "abc?x=1",
            "abc%2fdef",
            "a b",
        ] {
            assert!(
                validate_path_segment_id(bad).is_err(),
                "expected err for {bad:?}"
            );
        }
    }
}
