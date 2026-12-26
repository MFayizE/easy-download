use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::MethodRouter;
use axum::routing::{get, post};
use axum::{Json, Router};
use dm_protocol::receipt::Receipt;
use dm_protocol::v1::RemoteScope;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    EnqueueRequest, EnqueueResponse, ExtractDownloadRequest, ExtractDownloadResponse, FilePresence,
    HealthResponse, ListDownloadsResponse, ListFilter, MediaEnqueueRequest, MediaInspectRequest,
    MediaInspectResponse, MetalinkEnqueueRequest, NetworkInterfaceDto, NetworkSettingsDto,
    PostProcSettingsDto, PostProcSettingsView, PowerActionRequest, PowerActionResponse,
    PreviewDownloadResponse, RefreshRequest, RefreshResponse, RelinkRequest, RelinkResponse,
    ResumeRequest, RoutingRuleSpec, RuleTestRequest, RuleTestResponse, ScheduleConfig,
    SearchResponse, SettingsPatch, SettingsView, SftpApproveHostKeyRequest,
    SftpApproveHostKeyResponse, ShutdownRequest, SidecarApprovePathRequest, SidecarInstallRequest,
    SidecarStatusDto, SidecarUpdateDto, SigningKeyCreateRequest, SigningKeyListResponse,
    SigningKeyView, StreamEnqueueRequest, StreamInspectRequest, StreamInspectResponse,
    TorrentEnqueueRequest, VaultWriteRequest, VerifyRequest, VerifyResponse,
};
use dm_protocol::v1::{
    HandoffRequest, HandoffResponse, SavedRemoteCreateRequest, SavedRemoteListResponse,
    SavedRemoteView,
};
use dm_protocol::v1::{
    PluginExtractRequest, PluginExtractResponse, PluginInstallRequest, PluginInstallResponse,
    PluginListResponse, PluginView,
};
use dm_protocol::{ErrorCode, ErrorEnvelope, Redacted};
use futures_util::{SinkExt as _, StreamExt as _};
use serde::Deserialize;
use subtle::ConstantTimeEq as _;
use tokio::sync::{Semaphore, broadcast};
use tokio_util::sync::CancellationToken;

use crate::endpoint::IpcEndpoint;
use crate::error::IpcError;

/// What happens to the files of a download that leaves the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRemoval {
    /// Complete files stay.
    Keep,
    /// Complete files go to the recycle bin. `422` when there is none that can take them, and then
    /// nothing has changed.
    Trash,
    /// Complete files are deleted for good.
    Delete,
}

/// Hard HTTP JSON request body limit (`2 MiB`).
pub const MAX_IPC_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Maximum concurrent `/v1/events` WebSocket subscribers.
pub const MAX_WS_SUBSCRIBERS: usize = 32;
/// Default WebSocket progress batch interval (`100 ms`).
pub const DEFAULT_WS_INTERVAL_MS: u64 = 100;
/// Minimum WebSocket progress batch interval (`33 ms` ~= 30 Hz).
pub const MIN_WS_INTERVAL_MS: u64 = 33;
/// Maximum WebSocket progress batch interval (`1000 ms`).
pub const MAX_WS_INTERVAL_MS: u64 = 1000;
pub use dm_protocol::request_headers::{MAX_REQUEST_HEADERS, MAX_REQUEST_HEADERS_TOTAL_BYTES};

/// Validates caller-supplied HTTP request headers on `POST /v1/downloads` and
/// `POST /v1/downloads/{id}/refresh` (Phase 3 G-P3-1 backstop).
///
/// Rejects CR/LF/NUL/control/non-ASCII bytes, hop-by-hop/framing/engine-owned
/// header names (`Host`, `Range`, `If-Range`, `Content-Length`,
/// `Transfer-Encoding`, `Accept-Encoding`, `Connection`, `Upgrade`, `TE`,
/// `Expect`, and any `Proxy-*`), more than [`MAX_REQUEST_HEADERS`] headers, or
/// more than [`MAX_REQUEST_HEADERS_TOTAL_BYTES`] total bytes.
pub fn validate_request_headers(
    headers: &BTreeMap<String, Redacted<String>>,
) -> Result<(), ApiError> {
    dm_protocol::request_headers::check_request_headers(headers)
        .map_err(|problem| ApiError::bad_request(ErrorCode::InvalidUrl, problem.to_string()))
}

/// Boxed `Send` future alias used by [`DaemonService`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Structured API error returned by [`DaemonService`] handlers.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub envelope: ErrorEnvelope,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        code: ErrorCode,
        message: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            status,
            envelope: ErrorEnvelope::new(code, message, retryable),
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ErrorCode::Unauthorized,
            message,
            false,
        )
    }

    pub fn bad_request(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message, false)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::NotFound, message, false)
    }

    pub fn conflict(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message, false)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InternalError,
            message,
            false,
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.envelope)).into_response()
    }
}

/// 256-bit CSPRNG session bearer token for local IPC defense-in-depth.
#[derive(Clone)]
pub struct BearerToken {
    hex: Arc<str>,
}

impl fmt::Debug for BearerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl BearerToken {
    /// Generates a fresh 256-bit (64 lowercase hex chars) bearer token from OS CSPRNG.
    pub fn generate() -> Result<Self, IpcError> {
        let mut raw = [0u8; 32];
        getrandom::fill(&mut raw).map_err(|err| {
            IpcError::Protocol(format!(
                "OS CSPRNG failed generating IPC bearer token: {err}"
            ))
        })?;
        let mut hex = String::with_capacity(64);
        for b in raw {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(Self { hex: hex.into() })
    }

    /// Wraps an already-generated token string (primarily for tests).
    pub fn from_secret(secret: impl Into<String>) -> Self {
        Self {
            hex: secret.into().into(),
        }
    }

    /// Constant-time comparison against an incoming candidate token.
    pub fn verify(&self, candidate: &str) -> bool {
        let expected = self.hex.as_bytes();
        let actual = candidate.as_bytes();
        if expected.len() != actual.len() {
            return false;
        }
        bool::from(expected.ct_eq(actual))
    }

    /// Persists the token atomically with current-user-only OS ACLs (`0600` / SID DACL).
    pub fn write_to_file(&self, path: &Path) -> Result<(), IpcError> {
        dm_platform::write_secret_file_user_only(path, self.hex.as_bytes())?;
        Ok(())
    }

    /// Audited accessor for passing the token to an in-process test client.
    pub fn expose_secret(&self) -> &str {
        &self.hex
    }
}

/// Service interface implemented by `downdeck-daemon` and served over local IPC.
pub trait DaemonService: Send + Sync + 'static {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>>;
    fn stats(&self) -> BoxFuture<'_, Result<DownloadStatsResponse, ApiError>>;
    fn request_shutdown(&self, req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>>;
    fn enqueue(&self, req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>>;
    fn list_downloads(
        &self,
        filter: ListFilter,
        limit: u32,
        cursor: Option<String>,
    ) -> BoxFuture<'_, Result<ListDownloadsResponse, ApiError>>;
    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>>;
    /// Swarm view of a download (unredacted: the HTTP handler redacts it for remote callers).
    /// The default answers "not a torrent" so services that never run torrents need no code.
    fn download_peers(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadPeersResponse, ApiError>> {
        Box::pin(async move { Ok(dm_protocol::v1::DownloadPeersResponse::not_torrent(id)) })
    }
    /// The main reason why a download is slow, from what the daemon measured already.
    fn diagnose(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadDiagnostics, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(format!("download `{id}` not found"))) })
    }
    /// Folders of the newest downloads that can still be used, newest first. Implementations must
    /// offer a remote caller only folders inside its destination root.
    fn recent_folders(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::RecentFoldersResponse, ApiError>> {
        Box::pin(async { Ok(dm_protocol::v1::RecentFoldersResponse::default()) })
    }
    fn pause(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>>;
    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>>;
    fn resume(&self, id: String, req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>>;
    fn resume_all(&self, restart_from_zero: bool) -> BoxFuture<'_, Result<u32, ApiError>>;
    fn cancel(&self, id: String, req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>>;
    fn delete_download(
        &self,
        id: String,
        removal: FileRemoval,
    ) -> BoxFuture<'_, Result<(), ApiError>>;
    fn refresh(
        &self,
        id: String,
        req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>>;
    fn relink(
        &self,
        id: String,
        req: RelinkRequest,
    ) -> BoxFuture<'_, Result<RelinkResponse, ApiError>>;
    fn verify(
        &self,
        id: String,
        req: VerifyRequest,
    ) -> BoxFuture<'_, Result<VerifyResponse, ApiError>>;
    fn search_history(
        &self,
        query: String,
        presence: Option<FilePresence>,
        limit: u32,
        offset: u32,
    ) -> BoxFuture<'_, Result<SearchResponse, ApiError>>;
    fn get_settings(&self) -> BoxFuture<'_, Result<SettingsView, ApiError>>;
    fn update_settings(
        &self,
        patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>>;
    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, ApiError>>;
    fn create_rule(
        &self,
        rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>>;
    fn update_rule(
        &self,
        id: String,
        rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>>;
    fn delete_rule(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>>;
    fn test_rule(&self, req: RuleTestRequest) -> BoxFuture<'_, Result<RuleTestResponse, ApiError>>;
    fn get_schedule(&self) -> BoxFuture<'_, Result<ScheduleConfig, ApiError>>;
    fn update_schedule(
        &self,
        schedule: ScheduleConfig,
    ) -> BoxFuture<'_, Result<ScheduleConfig, ApiError>>;
    fn list_sidecars(&self) -> BoxFuture<'_, Result<Vec<SidecarStatusDto>, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn install_sidecar(
        &self,
        _name: String,
        _req: SidecarInstallRequest,
    ) -> BoxFuture<'_, Result<SidecarStatusDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn approve_sidecar_path(
        &self,
        _name: String,
        _req: SidecarApprovePathRequest,
    ) -> BoxFuture<'_, Result<SidecarStatusDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn check_sidecar_update(
        &self,
        _name: String,
    ) -> BoxFuture<'_, Result<SidecarUpdateDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn rollback_sidecar(&self, _name: String) -> BoxFuture<'_, Result<SidecarStatusDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn remove_sidecar(&self, _name: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sidecars not supported")) })
    }
    fn inspect_media(
        &self,
        _req: MediaInspectRequest,
    ) -> BoxFuture<'_, Result<MediaInspectResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("media inspect not supported")) })
    }
    fn enqueue_media(
        &self,
        _req: MediaEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("media enqueue not supported")) })
    }
    fn inspect_stream(
        &self,
        _req: StreamInspectRequest,
    ) -> BoxFuture<'_, Result<StreamInspectResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("streams not supported")) })
    }
    fn enqueue_stream(
        &self,
        _req: StreamEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("streams not supported")) })
    }
    fn extract_download(
        &self,
        _id: String,
        _req: ExtractDownloadRequest,
    ) -> BoxFuture<'_, Result<ExtractDownloadResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("extract not supported")) })
    }
    fn preview_download(
        &self,
        _id: String,
    ) -> BoxFuture<'_, Result<PreviewDownloadResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("preview not supported")) })
    }
    fn get_postproc_settings(&self) -> BoxFuture<'_, Result<PostProcSettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("postproc settings not supported")) })
    }
    fn update_postproc_settings(
        &self,
        _settings: PostProcSettingsDto,
    ) -> BoxFuture<'_, Result<PostProcSettingsView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("postproc settings not supported")) })
    }
    fn vault_set(
        &self,
        _kind: String,
        _req: VaultWriteRequest,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found("vault not supported")) })
    }
    fn vault_delete(
        &self,
        _kind: String,
        _label: Option<String>,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found("vault not supported")) })
    }
    fn set_power_action(
        &self,
        _req: PowerActionRequest,
    ) -> BoxFuture<'_, Result<PowerActionResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("power action not supported")) })
    }
    fn enqueue_metalink(
        &self,
        _req: MetalinkEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("metalink protocol not supported")) })
    }
    fn enqueue_torrent(
        &self,
        _req: TorrentEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("torrent protocol not supported")) })
    }
    fn approve_sftp_host_key(
        &self,
        _req: SftpApproveHostKeyRequest,
    ) -> BoxFuture<'_, Result<SftpApproveHostKeyResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("sftp host key approval not supported")) })
    }
    fn get_network_settings(&self) -> BoxFuture<'_, Result<NetworkSettingsDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("network settings not supported")) })
    }
    fn update_network_settings(
        &self,
        _settings: NetworkSettingsDto,
    ) -> BoxFuture<'_, Result<NetworkSettingsDto, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("network settings not supported")) })
    }
    fn list_network_interfaces(&self) -> BoxFuture<'_, Result<Vec<NetworkInterfaceDto>, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("network interfaces not supported")) })
    }
    /// Persists a freshly created remote API key row (Argon2id verifier only).
    fn remote_key_insert(&self, _rec: RemoteKeyRecord) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found("remote keys not supported")) })
    }
    /// Lists all remote keys (revoked included).
    fn remote_key_list(&self) -> BoxFuture<'_, Result<Vec<RemoteKeyRecord>, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("remote keys not supported")) })
    }
    /// Revokes a key; `Ok(false)` when unknown or already revoked.
    fn remote_key_revoke(&self, _id8: String) -> BoxFuture<'_, Result<bool, ApiError>> {
        Box::pin(async { Err(ApiError::not_found("remote keys not supported")) })
    }
    /// Looks a key up by id for credential verification (revoked rows included).
    fn remote_key_lookup(
        &self,
        _id8: String,
    ) -> BoxFuture<'_, Result<Option<RemoteKeyRecord>, ApiError>> {
        Box::pin(async { Ok(None) })
    }
    /// Records `last_used_at` (callers throttle to once per minute per key).
    fn remote_key_touch(&self, _id8: String, _now_ms: i64) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    /// Lists the saved remote daemons, without their keys.
    fn list_remotes(&self) -> BoxFuture<'_, Result<SavedRemoteListResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(REMOTES_UNSUPPORTED)) })
    }
    /// Saves a remote daemon; its key goes to the OS credential store.
    fn add_remote(
        &self,
        _req: SavedRemoteCreateRequest,
    ) -> BoxFuture<'_, Result<SavedRemoteView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(REMOTES_UNSUPPORTED)) })
    }
    /// Forgets a saved remote and its key.
    fn delete_remote(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found(REMOTES_UNSUPPORTED)) })
    }
    /// Gives a download to a saved remote.
    fn handoff(
        &self,
        _id: String,
        _req: HandoffRequest,
    ) -> BoxFuture<'_, Result<HandoffResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(REMOTES_UNSUPPORTED)) })
    }
    /// Lists the approved minisign keys.
    fn list_signing_keys(&self) -> BoxFuture<'_, Result<SigningKeyListResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(SIGNATURES_UNSUPPORTED)) })
    }
    /// Approves a minisign key.
    fn add_signing_key(
        &self,
        _req: SigningKeyCreateRequest,
    ) -> BoxFuture<'_, Result<SigningKeyView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(SIGNATURES_UNSUPPORTED)) })
    }
    /// Withdraws the approval of a minisign key.
    fn delete_signing_key(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found(SIGNATURES_UNSUPPORTED)) })
    }
    /// The signed receipt of a completed download.
    fn download_receipt(&self, _id: String) -> BoxFuture<'_, Result<Receipt, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(SIGNATURES_UNSUPPORTED)) })
    }
    /// Lists installed plugins (Phase 6 M6.6; default: daemon built without `plugins`).
    fn plugin_list(&self) -> BoxFuture<'_, Result<PluginListResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(PLUGINS_UNSUPPORTED)) })
    }
    /// Previews (no `approve_sha256`) or installs a plugin package.
    fn plugin_install(
        &self,
        _req: PluginInstallRequest,
    ) -> BoxFuture<'_, Result<PluginInstallResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(PLUGINS_UNSUPPORTED)) })
    }
    /// Enables or disables an installed plugin.
    fn plugin_set_enabled(
        &self,
        _id: String,
        _enabled: bool,
    ) -> BoxFuture<'_, Result<PluginView, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(PLUGINS_UNSUPPORTED)) })
    }
    /// Runs an enabled `extract` plugin once, on explicit request.
    fn plugin_extract(
        &self,
        _id: String,
        _url: String,
    ) -> BoxFuture<'_, Result<PluginExtractResponse, ApiError>> {
        Box::pin(async { Err(ApiError::not_found(PLUGINS_UNSUPPORTED)) })
    }
    /// Removes an installed plugin.
    fn plugin_remove(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Err(ApiError::not_found(PLUGINS_UNSUPPORTED)) })
    }
    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent>;
}

const SIGNATURES_UNSUPPORTED: &str = "signatures and receipts not supported";

async fn handle_list_signing_keys(
    State(state): State<AppState>,
) -> Result<Json<SigningKeyListResponse>, ApiError> {
    Ok(Json(state.service.list_signing_keys().await?))
}

async fn handle_add_signing_key(
    State(state): State<AppState>,
    Json(req): Json<SigningKeyCreateRequest>,
) -> Result<(StatusCode, Json<SigningKeyView>), ApiError> {
    let view = state.service.add_signing_key(req).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn handle_delete_signing_key(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.service.delete_signing_key(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_download_receipt(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Receipt>, ApiError> {
    Ok(Json(state.service.download_receipt(id).await?))
}

const REMOTES_UNSUPPORTED: &str = "saved remotes not supported";

async fn handle_list_remotes(
    State(state): State<AppState>,
) -> Result<Json<SavedRemoteListResponse>, ApiError> {
    Ok(Json(state.service.list_remotes().await?))
}

async fn handle_add_remote(
    State(state): State<AppState>,
    body: Result<Json<SavedRemoteCreateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<SavedRemoteView>), ApiError> {
    // The parser's own message may quote the body, which holds the key.
    let Json(req) = body.map_err(|_| {
        ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "expected label, url and api_key, and optionally pin_sha256",
        )
    })?;
    let view = state.service.add_remote(req).await?;
    Ok((StatusCode::CREATED, Json(view)))
}

async fn handle_delete_remote(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.service.delete_remote(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_handoff(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<HandoffRequest>,
) -> Result<Json<HandoffResponse>, ApiError> {
    Ok(Json(state.service.handoff(id, req).await?))
}

const PLUGINS_UNSUPPORTED: &str =
    "plugins not supported (daemon built without the `plugins` feature)";

/// Cheap syntactic guard on a `{id}` path segment (the registry validates it again).
fn check_plugin_id(id: &str) -> Result<(), ApiError> {
    let ok = (2..=64).contains(&id.len())
        && id.bytes().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-')
        })
        && !id.contains("..");
    if ok {
        Ok(())
    } else {
        Err(ApiError::not_found("plugin not found"))
    }
}

async fn handle_plugin_list(
    State(state): State<AppState>,
) -> Result<Json<PluginListResponse>, ApiError> {
    Ok(Json(state.service.plugin_list().await?))
}

async fn handle_plugin_install(
    State(state): State<AppState>,
    Json(req): Json<PluginInstallRequest>,
) -> Result<Json<PluginInstallResponse>, ApiError> {
    if req.dir.is_empty() || req.dir.len() > 4096 {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "invalid plugin directory",
        ));
    }
    Ok(Json(state.service.plugin_install(req).await?))
}

async fn handle_plugin_enable(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<PluginView>, ApiError> {
    check_plugin_id(&id)?;
    Ok(Json(state.service.plugin_set_enabled(id, true).await?))
}

async fn handle_plugin_disable(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<PluginView>, ApiError> {
    check_plugin_id(&id)?;
    Ok(Json(state.service.plugin_set_enabled(id, false).await?))
}

async fn handle_plugin_extract(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PluginExtractRequest>,
) -> Result<Json<PluginExtractResponse>, ApiError> {
    check_plugin_id(&id)?;
    if req.url.is_empty() || req.url.len() > 8192 {
        return Err(ApiError::bad_request(ErrorCode::InvalidUrl, "invalid URL"));
    }
    Ok(Json(state.service.plugin_extract(id, req.url).await?))
}

async fn handle_plugin_remove(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    check_plugin_id(&id)?;
    state.service.plugin_remove(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// One stored remote API key (verifier only; timestamps are epoch milliseconds).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteKeyRecord {
    pub id8: String,
    pub label: String,
    pub scope: RemoteScope,
    pub phc: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    pub revoked_at: Option<i64>,
}

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) service: Arc<dyn DaemonService>,
    pub(crate) token: BearerToken,
    pub(crate) ws_slots: Arc<Semaphore>,
    #[cfg(feature = "remote")]
    pub(crate) remote: Option<Arc<crate::remote::RemoteState>>,
}

/// Holds the remote WebSocket sub-cap guard of one upgrade request (always present as an
/// extension so the shared `/v1/events` handler needs no feature gating).
#[derive(Clone, Default)]
pub(crate) struct WsExtra {
    guard: Arc<std::sync::Mutex<Option<Box<dyn WsLease>>>>,
}

/// What an upgraded WebSocket holds for as long as it lives.
pub(crate) trait WsLease: Send + Sync {
    /// `true` once the credential that opened the socket has been revoked.
    fn revoked(&self) -> bool;
}

impl WsExtra {
    #[cfg(feature = "remote")]
    pub(crate) fn with(guard: crate::remote::RemoteWsGuard) -> Self {
        Self {
            guard: Arc::new(std::sync::Mutex::new(Some(Box::new(guard)))),
        }
    }

    /// Moves the guard (if any) out so it lives exactly as long as the WebSocket connection.
    fn take(&self) -> Option<Box<dyn WsLease>> {
        self.guard.lock().ok().and_then(|mut g| g.take())
    }
}

/// `(METHOD, route template)` pairs actually registered on the routers (test + policy source of truth).
pub type RouteDecl = (&'static str, &'static str);

struct Routes {
    router: Router<AppState>,
    decls: Vec<RouteDecl>,
}

impl Routes {
    fn new() -> Self {
        Self {
            router: Router::new(),
            decls: Vec::new(),
        }
    }

    /// Registers `path` with the handlers in `mr`; `methods` MUST list exactly the methods `mr`
    /// answers (a unit test proves declared == served for every route).
    fn add(
        mut self,
        path: &'static str,
        methods: &[&'static str],
        mr: MethodRouter<AppState>,
    ) -> Self {
        self.router = self.router.route(path, mr);
        self.decls.extend(methods.iter().map(|m| (*m, path)));
        self
    }
}

#[allow(clippy::too_many_lines)]
fn core_routes() -> Routes {
    use axum::routing::{delete, put};
    let r = Routes::new()
        .add("/v1/health", &["GET"], get(handle_health))
        .add("/v1/stats", &["GET"], get(handle_stats))
        .add("/v1/daemon/shutdown", &["POST"], post(handle_shutdown))
        .add(
            "/v1/downloads",
            &["POST", "GET"],
            post(handle_enqueue).get(handle_list),
        )
        .add(
            "/v1/downloads/{id}",
            &["GET", "DELETE"],
            get(handle_get_download).delete(handle_delete_download),
        )
        .add("/v1/downloads/{id}/peers", &["GET"], get(handle_peers))
        .add(
            "/v1/downloads/{id}/diagnostics",
            &["GET"],
            get(handle_diagnostics),
        )
        .add("/v1/folders/recent", &["GET"], get(handle_recent_folders))
        .add("/v1/downloads/{id}/pause", &["POST"], post(handle_pause))
        .add("/v1/downloads/pause-all", &["POST"], post(handle_pause_all))
        .add("/v1/downloads/{id}/resume", &["POST"], post(handle_resume))
        .add(
            "/v1/downloads/resume-all",
            &["POST"],
            post(handle_resume_all),
        )
        .add("/v1/downloads/{id}/cancel", &["POST"], post(handle_cancel))
        .add(
            "/v1/downloads/{id}/refresh",
            &["POST"],
            post(handle_refresh),
        )
        .add("/v1/downloads/{id}/relink", &["POST"], post(handle_relink))
        .add("/v1/downloads/{id}/verify", &["POST"], post(handle_verify))
        .add("/v1/history/search", &["GET"], get(handle_search))
        .add(
            "/v1/settings",
            &["GET", "PUT"],
            get(handle_get_settings).put(handle_update_settings),
        )
        .add(
            "/v1/rules",
            &["GET", "POST"],
            get(handle_list_rules).post(handle_create_rule),
        )
        .add("/v1/rules/test", &["POST"], post(handle_test_rule))
        .add(
            "/v1/rules/{id}",
            &["PUT", "DELETE"],
            put(handle_update_rule).delete(handle_delete_rule),
        )
        .add(
            "/v1/schedule",
            &["GET", "PUT"],
            get(handle_get_schedule).put(handle_update_schedule),
        )
        .add("/v1/sidecars", &["GET"], get(handle_list_sidecars))
        .add(
            "/v1/sidecars/{name}",
            &["DELETE"],
            delete(handle_remove_sidecar),
        )
        .add(
            "/v1/sidecars/{name}/install",
            &["POST"],
            post(handle_install_sidecar),
        )
        .add(
            "/v1/sidecars/{name}/approve-path",
            &["POST"],
            post(handle_approve_sidecar_path),
        )
        .add(
            "/v1/sidecars/{name}/check-update",
            &["POST"],
            post(handle_check_sidecar_update),
        )
        .add(
            "/v1/sidecars/{name}/rollback",
            &["POST"],
            post(handle_rollback_sidecar),
        )
        .add("/v1/media/inspect", &["POST"], post(handle_inspect_media))
        .add("/v1/media/enqueue", &["POST"], post(handle_enqueue_media))
        .add(
            "/v1/streams/inspect",
            &["POST"],
            post(handle_inspect_stream),
        )
        .add("/v1/streams", &["POST"], post(handle_enqueue_stream))
        .add(
            "/v1/downloads/{id}/extract",
            &["POST"],
            post(handle_extract_download),
        )
        .add(
            "/v1/downloads/{id}/preview",
            &["POST"],
            post(handle_preview_download),
        )
        .add(
            "/v1/postproc/settings",
            &["GET", "PUT"],
            get(handle_get_postproc_settings).put(handle_update_postproc_settings),
        )
        // Strictly write-only vault endpoint: NO GET handler registered!
        .add(
            "/v1/vault/{kind}",
            &["POST", "DELETE"],
            post(handle_vault_set).delete(handle_vault_delete),
        )
        .add("/v1/power-action", &["POST"], post(handle_set_power_action))
        .add(
            "/v1/protocols/metalink",
            &["POST"],
            post(handle_enqueue_metalink),
        )
        .add(
            "/v1/protocols/torrent",
            &["POST"],
            post(handle_enqueue_torrent),
        )
        .add(
            "/v1/sftp/approve-host-key",
            &["POST"],
            post(handle_approve_sftp_host_key),
        )
        .add(
            "/v1/network/settings",
            &["GET", "PUT"],
            get(handle_get_network_settings).put(handle_update_network_settings),
        )
        .add(
            "/v1/network/interfaces",
            &["GET"],
            get(handle_list_network_interfaces),
        )
        .add("/v1/events", &["GET"], get(handle_events_ws))
        // Phase 7 M7.4b: saved remotes and hand-off are LocalOnly (see `remote::policy`).
        .add(
            "/v1/remotes",
            &["GET", "POST"],
            get(handle_list_remotes).post(handle_add_remote),
        )
        .add(
            "/v1/remotes/{id}",
            &["DELETE"],
            axum::routing::delete(handle_delete_remote),
        )
        .add(
            "/v1/downloads/{id}/handoff",
            &["POST"],
            post(handle_handoff),
        )
        // Phase 7 M7.5: which keys are trusted is LocalOnly; a receipt is Read.
        .add(
            "/v1/signing-keys",
            &["GET", "POST"],
            get(handle_list_signing_keys).post(handle_add_signing_key),
        )
        .add(
            "/v1/signing-keys/{id}",
            &["DELETE"],
            axum::routing::delete(handle_delete_signing_key),
        )
        .add(
            "/v1/downloads/{id}/receipt",
            &["GET"],
            get(handle_download_receipt),
        )
        // Phase 6 M6.6: plugin management is LocalOnly (see `remote::policy`).
        .add("/v1/plugins", &["GET"], get(handle_plugin_list))
        .add(
            "/v1/plugins/install",
            &["POST"],
            post(handle_plugin_install),
        )
        .add(
            "/v1/plugins/{id}/enable",
            &["POST"],
            post(handle_plugin_enable),
        )
        .add(
            "/v1/plugins/{id}/disable",
            &["POST"],
            post(handle_plugin_disable),
        )
        .add(
            "/v1/plugins/{id}/extract",
            &["POST"],
            post(handle_plugin_extract),
        )
        .add(
            "/v1/plugins/{id}",
            &["DELETE"],
            axum::routing::delete(handle_plugin_remove),
        );
    #[cfg(feature = "remote")]
    let r = r
        .add(
            "/v1/remote/keys",
            &["GET", "POST"],
            get(handle_remote_key_list).post(handle_remote_key_create),
        )
        .add(
            "/v1/remote/keys/{id8}",
            &["DELETE"],
            delete(handle_remote_key_revoke),
        );
    r
}

/// Routes that exist ONLY on the remote listener (cookie session management).
#[cfg(feature = "remote")]
fn remote_only_routes() -> Routes {
    use axum::routing::delete;
    Routes::new().add(
        "/v1/auth/session",
        &["POST", "GET", "DELETE"],
        post(crate::remote::handle_login)
            .get(crate::remote::handle_session_info)
            .merge(delete(crate::remote::handle_logout)),
    )
}

/// Every `(method, template)` the LOCAL router serves.
#[must_use]
pub fn local_route_decls() -> Vec<RouteDecl> {
    core_routes().decls
}

/// Every `(method, template)` the REMOTE router can serve (core + remote-only routes).
#[cfg(feature = "remote")]
#[must_use]
pub fn remote_route_decls() -> Vec<RouteDecl> {
    let mut d = core_routes().decls;
    d.extend(remote_only_routes().decls);
    d
}

fn new_state(
    service: Arc<dyn DaemonService>,
    token: BearerToken,
    #[cfg(feature = "remote")] remote: Option<Arc<crate::remote::RemoteState>>,
) -> AppState {
    AppState {
        service,
        token,
        ws_slots: Arc::new(Semaphore::new(MAX_WS_SUBSCRIBERS)),
        #[cfg(feature = "remote")]
        remote,
    }
}

/// Builds the authenticated `/v1/...` `axum::Router` enforcing constant-time
/// bearer auth, unexpected-`Origin` rejection, and the `2 MiB` JSON body limit.
pub fn build_router(service: Arc<dyn DaemonService>, token: BearerToken) -> Router {
    #[cfg(feature = "remote")]
    let state = new_state(service, token, None);
    #[cfg(not(feature = "remote"))]
    let state = new_state(service, token);
    local_router(state)
}

/// Local router that can also revoke remote keys / sessions (daemon with `--listen-remote`).
#[cfg(feature = "remote")]
pub fn build_router_with_remote(
    service: Arc<dyn DaemonService>,
    token: BearerToken,
    remote: Arc<crate::remote::RemoteState>,
) -> Router {
    local_router(new_state(service, token, Some(remote)))
}

fn local_router(state: AppState) -> Router {
    core_routes()
        .router
        .layer(DefaultBodyLimit::max(MAX_IPC_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_and_origin_middleware,
        ))
        .with_state(state)
}

/// Remote router: same handlers, separate middleware stack (never accepts the local file token).
#[cfg(feature = "remote")]
pub(crate) fn build_remote_router(
    service: Arc<dyn DaemonService>,
    token: BearerToken,
    remote: Arc<crate::remote::RemoteState>,
) -> Router {
    let base_path = remote.cfg.base_path.clone();
    let state = new_state(service, token, Some(remote));
    let mut router = core_routes().router;
    router = router.merge(remote_only_routes().router);
    let router = router
        .layer(DefaultBodyLimit::max(MAX_IPC_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            crate::remote::remote_middleware,
        ))
        .with_state(state);
    match base_path {
        Some(base) => crate::remote::base_path::mount(router, &base),
        None => router,
    }
}

async fn auth_and_origin_middleware(
    State(state): State<AppState>,
    mut req: Request,
    next: Next,
) -> Response {
    req.extensions_mut().insert(WsExtra::default());
    // Reject unexpected browser `Origin` headers (CSRF / DNS-rebinding defense).
    if req.headers().contains_key(http::header::ORIGIN) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            ErrorCode::Unauthorized,
            "unexpected Origin header rejected on local IPC",
            false,
        )
        .into_response();
    }

    let auth_ok = req
        .headers()
        .get(http::header::AUTHORIZATION)
        .and_then(|v: &HeaderValue| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|candidate| state.token.verify(candidate));

    if !auth_ok {
        return ApiError::unauthorized("missing or invalid IPC bearer token").into_response();
    }

    next.run(req).await
}

async fn handle_health(State(state): State<AppState>) -> Result<Json<HealthResponse>, ApiError> {
    Ok(Json(state.service.health().await?))
}

async fn handle_stats(
    State(state): State<AppState>,
) -> Result<Json<DownloadStatsResponse>, ApiError> {
    Ok(Json(state.service.stats().await?))
}

async fn handle_shutdown(
    State(state): State<AppState>,
    body: Option<Json<ShutdownRequest>>,
) -> Result<StatusCode, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    state.service.request_shutdown(req).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn handle_enqueue(
    State(state): State<AppState>,
    Json(req): Json<EnqueueRequest>,
) -> Result<(StatusCode, Json<EnqueueResponse>), ApiError> {
    validate_request_headers(&req.headers)?;
    let resp = state.service.enqueue(req).await?;
    Ok((StatusCode::CREATED, Json(resp)))
}

#[derive(Debug, Deserialize)]
struct ListQuery {
    /// One state, or several with commas between them.
    state: Option<String>,
    category: Option<String>,
    min_bytes: Option<u64>,
    created_after_ms: Option<i64>,
    limit: Option<u32>,
    cursor: Option<String>,
}

async fn handle_list(
    State(state): State<AppState>,
    Query(q): Query<ListQuery>,
) -> Result<Json<ListDownloadsResponse>, ApiError> {
    let filter = ListFilter {
        states: parse_state_list(q.state.as_deref().unwrap_or_default())?,
        category: q.category,
        min_bytes: q.min_bytes,
        created_after_ms: q.created_after_ms,
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let resp = state
        .service
        .list_downloads(filter, limit, q.cursor)
        .await?;
    Ok(Json(resp))
}

async fn handle_get_download(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<DownloadDetail>, ApiError> {
    Ok(Json(state.service.get_download(id).await?))
}

/// `GET /v1/downloads/{id}/peers`. Peer addresses are other people's IPs: they are served to the
/// local OS-secured IPC caller only, never over the network (design ruling c).
async fn handle_peers(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<dm_protocol::v1::DownloadPeersResponse>, ApiError> {
    let full = state.service.download_peers(id).await?;
    Ok(Json(if crate::caller::is_remote() {
        full.redacted()
    } else {
        full
    }))
}

async fn handle_diagnostics(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<dm_protocol::v1::DownloadDiagnostics>, ApiError> {
    Ok(Json(state.service.diagnose(id).await?))
}

async fn handle_recent_folders(
    State(state): State<AppState>,
) -> Result<Json<dm_protocol::v1::RecentFoldersResponse>, ApiError> {
    Ok(Json(state.service.recent_folders().await?))
}

async fn handle_pause(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.service.pause(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Serialize)]
struct BulkActionResponse {
    affected: u32,
}

async fn handle_pause_all(
    State(state): State<AppState>,
) -> Result<Json<BulkActionResponse>, ApiError> {
    let affected = state.service.pause_all().await?;
    Ok(Json(BulkActionResponse { affected }))
}

async fn handle_resume(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<ResumeRequest>>,
) -> Result<StatusCode, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    state.service.resume(id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_resume_all(
    State(state): State<AppState>,
    body: Option<Json<ResumeRequest>>,
) -> Result<Json<BulkActionResponse>, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let affected = state.service.resume_all(req.restart_from_zero).await?;
    Ok(Json(BulkActionResponse { affected }))
}

async fn handle_cancel(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<CancelRequest>>,
) -> Result<StatusCode, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    state.service.cancel(id, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
struct DeleteQuery {
    #[serde(default)]
    delete_file: bool,
    /// Goes before `delete_file`.
    #[serde(default)]
    trash: bool,
}

async fn handle_delete_download(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode, ApiError> {
    let removal = match (q.trash, q.delete_file) {
        (true, _) => FileRemoval::Trash,
        (false, true) => FileRemoval::Delete,
        (false, false) => FileRemoval::Keep,
    };
    state.service.delete_download(id, removal).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_refresh(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RefreshRequest>,
) -> Result<Json<RefreshResponse>, ApiError> {
    validate_request_headers(&req.headers)?;
    Ok(Json(state.service.refresh(id, req).await?))
}

async fn handle_relink(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RelinkRequest>,
) -> Result<Json<RelinkResponse>, ApiError> {
    Ok(Json(state.service.relink(id, req).await?))
}

async fn handle_verify(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<VerifyRequest>>,
) -> Result<Json<VerifyResponse>, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    Ok(Json(state.service.verify(id, req).await?))
}

#[derive(Debug, Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    presence: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}

async fn handle_search(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, ApiError> {
    let presence = match query.presence.as_deref() {
        None | Some("") => None,
        Some(raw) => Some(parse_file_presence(raw).ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, format!("unknown presence `{raw}`"))
        })?),
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0);
    Ok(Json(
        state
            .service
            .search_history(query.q, presence, limit, offset)
            .await?,
    ))
}

async fn handle_get_settings(
    State(state): State<AppState>,
) -> Result<Json<SettingsView>, ApiError> {
    Ok(Json(state.service.get_settings().await?))
}

async fn handle_update_settings(
    State(state): State<AppState>,
    Json(patch): Json<SettingsPatch>,
) -> Result<Json<SettingsView>, ApiError> {
    Ok(Json(state.service.update_settings(patch).await?))
}

async fn handle_list_rules(
    State(state): State<AppState>,
) -> Result<Json<Vec<RoutingRuleSpec>>, ApiError> {
    Ok(Json(state.service.list_rules().await?))
}

async fn handle_create_rule(
    State(state): State<AppState>,
    Json(rule): Json<RoutingRuleSpec>,
) -> Result<(StatusCode, Json<RoutingRuleSpec>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(state.service.create_rule(rule).await?),
    ))
}

async fn handle_update_rule(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    Json(rule): Json<RoutingRuleSpec>,
) -> Result<Json<RoutingRuleSpec>, ApiError> {
    Ok(Json(state.service.update_rule(id, rule).await?))
}

async fn handle_delete_rule(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.service.delete_rule(id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_test_rule(
    State(state): State<AppState>,
    Json(req): Json<RuleTestRequest>,
) -> Result<Json<RuleTestResponse>, ApiError> {
    Ok(Json(state.service.test_rule(req).await?))
}

async fn handle_get_schedule(
    State(state): State<AppState>,
) -> Result<Json<ScheduleConfig>, ApiError> {
    Ok(Json(state.service.get_schedule().await?))
}

async fn handle_update_schedule(
    State(state): State<AppState>,
    Json(schedule): Json<ScheduleConfig>,
) -> Result<Json<ScheduleConfig>, ApiError> {
    Ok(Json(state.service.update_schedule(schedule).await?))
}

#[derive(Debug, Deserialize)]
struct EventsQuery {
    interval_ms: Option<u64>,
}

async fn handle_events_ws(
    State(state): State<AppState>,
    Extension(extra): Extension<WsExtra>,
    Query(q): Query<EventsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let permit = Arc::clone(&state.ws_slots)
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                ErrorCode::Conflict,
                "maximum WebSocket event subscriber limit (32) reached",
                true,
            )
        })?;
    let interval_ms = q
        .interval_ms
        .unwrap_or(DEFAULT_WS_INTERVAL_MS)
        .clamp(MIN_WS_INTERVAL_MS, MAX_WS_INTERVAL_MS);
    let rx = state.service.subscribe_events();
    let hold = extra.take();
    Ok(ws.on_upgrade(move |socket| async move {
        drive_events_ws(socket, rx, interval_ms, permit, hold).await;
    }))
}

async fn drive_events_ws(
    socket: WebSocket,
    mut rx: broadcast::Receiver<DownloadEvent>,
    interval_ms: u64,
    _permit: tokio::sync::OwnedSemaphorePermit,
    lease: Option<Box<dyn WsLease>>,
) {
    let revoked = || lease.as_ref().is_some_and(|l| l.revoked());
    let (mut sink, mut stream) = socket.split();
    let min_gap = Duration::from_millis(interval_ms);
    let mut last_progress_sent: Option<Instant> = None;
    let mut pending_progress: Option<DownloadEvent> = None;
    let mut flush_tick = tokio::time::interval(min_gap);
    flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            ws_in = stream.next() => {
                match ws_in {
                    Some(Ok(Message::Ping(payload))) => {
                        if sink.send(Message::Pong(payload)).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    _ => {}
                }
            }
            _ = flush_tick.tick() => {
                if revoked() {
                    break;
                }
                if let Some(evt) = pending_progress.take() {
                    last_progress_sent = Some(Instant::now());
                    if send_event_json(&mut sink, &evt).await.is_err() {
                        break;
                    }
                }
            }
            evt_res = rx.recv() => {
                if revoked() {
                    break;
                }
                match evt_res {
                    Ok(evt @ DownloadEvent::ProgressBatch(_)) => {
                        let due = last_progress_sent.is_none_or(|t| t.elapsed() >= min_gap);
                        if due {
                            pending_progress = None;
                            last_progress_sent = Some(Instant::now());
                            if send_event_json(&mut sink, &evt).await.is_err() {
                                break;
                            }
                        } else {
                            pending_progress = Some(evt);
                        }
                    }
                    Ok(discrete_evt) => {
                        if send_event_json(&mut sink, &discrete_evt).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        let lagged = DownloadEvent::Lagged { missed };
                        if send_event_json(&mut sink, &lagged).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

async fn send_event_json(
    sink: &mut futures_util::stream::SplitSink<WebSocket, Message>,
    event: &DownloadEvent,
) -> Result<(), ()> {
    let payload = serde_json::to_string(event).map_err(|_| ())?;
    sink.send(Message::Text(payload.into()))
        .await
        .map_err(|_| ())
}

#[derive(Debug, Deserialize)]
struct VaultDeleteQuery {
    label: Option<String>,
}

async fn handle_list_sidecars(
    State(state): State<AppState>,
) -> Result<Json<Vec<SidecarStatusDto>>, ApiError> {
    Ok(Json(state.service.list_sidecars().await?))
}

async fn handle_install_sidecar(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(req): Json<SidecarInstallRequest>,
) -> Result<Json<SidecarStatusDto>, ApiError> {
    Ok(Json(state.service.install_sidecar(name, req).await?))
}

async fn handle_approve_sidecar_path(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
    Json(req): Json<SidecarApprovePathRequest>,
) -> Result<Json<SidecarStatusDto>, ApiError> {
    Ok(Json(state.service.approve_sidecar_path(name, req).await?))
}

async fn handle_check_sidecar_update(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<SidecarUpdateDto>, ApiError> {
    Ok(Json(state.service.check_sidecar_update(name).await?))
}

async fn handle_rollback_sidecar(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<SidecarStatusDto>, ApiError> {
    Ok(Json(state.service.rollback_sidecar(name).await?))
}

async fn handle_remove_sidecar(
    State(state): State<AppState>,
    AxumPath(name): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    state.service.remove_sidecar(name).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_inspect_media(
    State(state): State<AppState>,
    Json(req): Json<MediaInspectRequest>,
) -> Result<Json<MediaInspectResponse>, ApiError> {
    validate_request_headers(&req.headers)?;
    Ok(Json(state.service.inspect_media(req).await?))
}

/// The stream routes answer any unreadable body, unknown fields included, with `400`, and do not
/// quote it back: it may hold a cookie.
fn stream_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    match body {
        Ok(Json(req)) => Ok(req),
        Err(rejection) if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                ErrorCode::PayloadTooLarge,
                "request body is too large",
                false,
            ))
        }
        Err(_) => Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "invalid stream request body (unknown or malformed field)",
        )),
    }
}

async fn handle_inspect_stream(
    State(state): State<AppState>,
    body: Result<Json<StreamInspectRequest>, JsonRejection>,
) -> Result<Json<StreamInspectResponse>, ApiError> {
    let req = stream_body(body)?;
    validate_request_headers(&req.headers)?;
    Ok(Json(state.service.inspect_stream(req).await?))
}

async fn handle_enqueue_stream(
    State(state): State<AppState>,
    body: Result<Json<StreamEnqueueRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<EnqueueResponse>), ApiError> {
    let req = stream_body(body)?;
    validate_request_headers(&req.headers)?;
    let resp = state.service.enqueue_stream(req).await?;
    Ok((StatusCode::CREATED, Json(resp)))
}

async fn handle_enqueue_media(
    State(state): State<AppState>,
    Json(req): Json<MediaEnqueueRequest>,
) -> Result<(StatusCode, Json<EnqueueResponse>), ApiError> {
    let resp = state.service.enqueue_media(req).await?;
    Ok((StatusCode::CREATED, Json(resp)))
}

async fn handle_extract_download(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<ExtractDownloadRequest>>,
) -> Result<Json<ExtractDownloadResponse>, ApiError> {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    Ok(Json(state.service.extract_download(id, req).await?))
}

async fn handle_preview_download(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<PreviewDownloadResponse>, ApiError> {
    Ok(Json(state.service.preview_download(id).await?))
}

async fn handle_get_postproc_settings(
    State(state): State<AppState>,
) -> Result<Json<PostProcSettingsView>, ApiError> {
    Ok(Json(state.service.get_postproc_settings().await?))
}

async fn handle_update_postproc_settings(
    State(state): State<AppState>,
    Json(settings): Json<PostProcSettingsDto>,
) -> Result<Json<PostProcSettingsView>, ApiError> {
    Ok(Json(
        state.service.update_postproc_settings(settings).await?,
    ))
}

#[cfg(feature = "remote")]
async fn handle_remote_key_create(
    State(state): State<AppState>,
    Json(req): Json<dm_protocol::v1::RemoteKeyCreateRequest>,
) -> Result<(StatusCode, Json<dm_protocol::v1::RemoteKeyCreateResponse>), ApiError> {
    let label = req.label.trim();
    if label.is_empty() || label.chars().count() > 64 || label.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "label must be 1..=64 characters without control characters",
        ));
    }
    let generated =
        crate::remote::keys::generate_key().map_err(|e| ApiError::internal(e.to_string()))?;
    let secret = crate::remote::keys::parse_key(&generated.full)
        .map(|p| p.secret.to_owned())
        .ok_or_else(|| ApiError::internal("generated key failed self-check"))?;
    let phc = tokio::task::spawn_blocking(move || crate::remote::keys::hash_secret(&secret))
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let created_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    state
        .service
        .remote_key_insert(RemoteKeyRecord {
            id8: generated.id8.clone(),
            label: label.to_owned(),
            scope: req.scope,
            phc,
            created_at,
            last_used_at: None,
            revoked_at: None,
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(dm_protocol::v1::RemoteKeyCreateResponse {
            id8: generated.id8,
            label: label.to_owned(),
            scope: req.scope,
            key: Redacted::new(generated.full),
        }),
    ))
}

#[cfg(feature = "remote")]
async fn handle_remote_key_list(
    State(state): State<AppState>,
) -> Result<Json<dm_protocol::v1::RemoteKeyListResponse>, ApiError> {
    let items = state
        .service
        .remote_key_list()
        .await?
        .into_iter()
        .map(|r| dm_protocol::v1::RemoteKeyView {
            id8: r.id8,
            label: r.label,
            scope: r.scope,
            created_at: r.created_at,
            last_used_at: r.last_used_at,
            revoked_at: r.revoked_at,
        })
        .collect();
    Ok(Json(dm_protocol::v1::RemoteKeyListResponse { items }))
}

#[cfg(feature = "remote")]
async fn handle_remote_key_revoke(
    State(state): State<AppState>,
    AxumPath(id8): AxumPath<String>,
) -> Result<StatusCode, ApiError> {
    if !state.service.remote_key_revoke(id8.clone()).await? {
        return Err(ApiError::not_found(
            "remote key not found or already revoked",
        ));
    }
    // Instant revocation: verified-key cache AND every cookie session issued from this key.
    if let Some(remote) = &state.remote {
        remote.revoke_key(&id8);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_vault_set(
    State(state): State<AppState>,
    AxumPath(kind): AxumPath<String>,
    Json(req): Json<VaultWriteRequest>,
) -> Result<StatusCode, ApiError> {
    state.service.vault_set(kind, req).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_vault_delete(
    State(state): State<AppState>,
    AxumPath(kind): AxumPath<String>,
    Query(q): Query<VaultDeleteQuery>,
) -> Result<StatusCode, ApiError> {
    state.service.vault_delete(kind, q.label).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn handle_set_power_action(
    State(state): State<AppState>,
    Json(req): Json<PowerActionRequest>,
) -> Result<Json<PowerActionResponse>, ApiError> {
    Ok(Json(state.service.set_power_action(req).await?))
}

async fn handle_enqueue_metalink(
    State(state): State<AppState>,
    Json(req): Json<MetalinkEnqueueRequest>,
) -> Result<(StatusCode, Json<EnqueueResponse>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(state.service.enqueue_metalink(req).await?),
    ))
}

async fn handle_enqueue_torrent(
    State(state): State<AppState>,
    Json(req): Json<TorrentEnqueueRequest>,
) -> Result<(StatusCode, Json<EnqueueResponse>), ApiError> {
    Ok((
        StatusCode::CREATED,
        Json(state.service.enqueue_torrent(req).await?),
    ))
}

async fn handle_approve_sftp_host_key(
    State(state): State<AppState>,
    Json(req): Json<SftpApproveHostKeyRequest>,
) -> Result<Json<SftpApproveHostKeyResponse>, ApiError> {
    Ok(Json(state.service.approve_sftp_host_key(req).await?))
}

async fn handle_get_network_settings(
    State(state): State<AppState>,
) -> Result<Json<NetworkSettingsDto>, ApiError> {
    Ok(Json(state.service.get_network_settings().await?))
}

async fn handle_update_network_settings(
    State(state): State<AppState>,
    Json(settings): Json<NetworkSettingsDto>,
) -> Result<Json<NetworkSettingsDto>, ApiError> {
    Ok(Json(state.service.update_network_settings(settings).await?))
}

async fn handle_list_network_interfaces(
    State(state): State<AppState>,
) -> Result<Json<Vec<NetworkInterfaceDto>>, ApiError> {
    Ok(Json(state.service.list_network_interfaces().await?))
}

/// `Running` or `Queued,Running`; nothing means every state. Each state is kept once.
fn parse_state_list(raw: &str) -> Result<Vec<DownloadState>, ApiError> {
    let mut states = Vec::new();
    if raw.is_empty() {
        return Ok(states);
    }
    for name in raw.split(',') {
        let state = parse_download_state(name).ok_or_else(|| {
            ApiError::bad_request(ErrorCode::InvalidUrl, format!("unknown state `{name}`"))
        })?;
        if !states.contains(&state) {
            states.push(state);
        }
    }
    Ok(states)
}

fn parse_download_state(raw: &str) -> Option<DownloadState> {
    match raw.to_ascii_lowercase().as_str() {
        "queued" => Some(DownloadState::Queued),
        "probing" => Some(DownloadState::Probing),
        "running" => Some(DownloadState::Running),
        "paused" => Some(DownloadState::Paused),
        "awaitingrefresh" | "awaiting_refresh" => Some(DownloadState::AwaitingRefresh),
        "verifying" => Some(DownloadState::Verifying),
        "finalizing" => Some(DownloadState::Finalizing),
        "completed" => Some(DownloadState::Completed),
        "failed" => Some(DownloadState::Failed),
        "cancelled" | "canceled" => Some(DownloadState::Cancelled),
        _ => None,
    }
}

fn parse_file_presence(raw: &str) -> Option<FilePresence> {
    match raw.to_ascii_lowercase().as_str() {
        "notfinalized" | "not_finalized" => Some(FilePresence::NotFinalized),
        "present" => Some(FilePresence::Present),
        "relocated" => Some(FilePresence::Relocated),
        "missing" => Some(FilePresence::Missing),
        _ => None,
    }
}

/// Starts serving the authenticated `/v1/...` HTTP + WebSocket API over the
/// OS-secured local IPC endpoint until `shutdown` is cancelled.
pub async fn serve_ipc(
    endpoint: IpcEndpoint,
    token: BearerToken,
    service: Arc<dyn DaemonService>,
    shutdown: CancellationToken,
) -> Result<(), IpcError> {
    serve_ipc_router(endpoint, build_router(service, token), shutdown).await
}

/// Serves an already-built local router (e.g. [`build_router_with_remote`]) over the OS-secured
/// local IPC endpoint until `shutdown` is cancelled.
pub async fn serve_ipc_router(
    endpoint: IpcEndpoint,
    router: Router,
    shutdown: CancellationToken,
) -> Result<(), IpcError> {
    match endpoint {
        #[cfg(windows)]
        IpcEndpoint::NamedPipe(pipe_name) => {
            let listener = windows_pipe::NamedPipeListener::bind(pipe_name)?;
            axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
                .map_err(IpcError::Io)
        }
        #[cfg(unix)]
        IpcEndpoint::UnixSocket(sock_path) => {
            let listener = unix_sock::UnixIpcListener::bind(&sock_path)?;
            let res = axum::serve(listener, router)
                .with_graceful_shutdown(shutdown.cancelled_owned())
                .await
                .map_err(IpcError::Io);
            let _ = std::fs::remove_file(&sock_path);
            res
        }
    }
}

#[cfg(windows)]
mod windows_pipe {
    use std::io;
    use std::sync::Arc;
    use std::time::Duration;

    use axum::serve::Listener;
    use dm_platform::windows::{OwnedSecurityDescriptor, create_user_only_named_pipe};
    use tokio::net::windows::named_pipe::NamedPipeServer;
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use crate::error::IpcError;

    /// Pre-warmed kernel listening pipe backlog (Windows Named Pipe equivalent
    /// of TCP `listen(fd, 8)`), eliminating `ERROR_PIPE_BUSY` under 50+ client bursts.
    const PIPE_LISTEN_BACKLOG: usize = 8;

    /// Custom Windows Named Pipe `axum::serve::Listener` implementing:
    /// - Current-user SID SDDL (`D:(A;;GA;;;<USER_SID>)`) via `dm-platform`
    /// - `reject_remote_clients(true)`
    /// - Pre-warmed kernel listen backlog (`8` concurrent listening instances)
    ///   with immediate replacement creation BEFORE handing off each accepted stream
    /// - Bounded exponential backoff (`10 ms -> 50 ms -> 200 ms`, cap `500 ms`)
    ///   on transient Win32 errors.
    pub struct NamedPipeListener {
        rx: mpsc::Receiver<NamedPipeServer>,
        stop: CancellationToken,
    }

    impl Drop for NamedPipeListener {
        fn drop(&mut self) {
            self.stop.cancel();
        }
    }

    impl NamedPipeListener {
        pub fn bind(pipe_name: String) -> Result<Self, IpcError> {
            let sd = Arc::new(OwnedSecurityDescriptor::for_current_user()?);
            let mut initial_instances = Vec::with_capacity(PIPE_LISTEN_BACKLOG);
            initial_instances.push(create_user_only_named_pipe(&pipe_name, true, &sd)?);
            for _ in 1..PIPE_LISTEN_BACKLOG {
                initial_instances.push(create_user_only_named_pipe(&pipe_name, false, &sd)?);
            }

            let (tx, rx) = mpsc::channel::<NamedPipeServer>(64);
            let stop = CancellationToken::new();
            let pipe_arc: Arc<str> = pipe_name.into();

            for server in initial_instances {
                let tx = tx.clone();
                let sd = Arc::clone(&sd);
                let pipe = Arc::clone(&pipe_arc);
                let stop = stop.clone();
                tokio::spawn(async move {
                    accept_worker(pipe, sd, server, tx, stop).await;
                });
            }

            Ok(Self { rx, stop })
        }
    }

    async fn accept_worker(
        pipe_name: Arc<str>,
        sd: Arc<OwnedSecurityDescriptor>,
        mut current: NamedPipeServer,
        tx: mpsc::Sender<NamedPipeServer>,
        stop: CancellationToken,
    ) {
        let mut backoff_ms: u64 = 10;
        loop {
            let connect_res = tokio::select! {
                biased;
                () = stop.cancelled() => return,
                res = current.connect() => res,
            };

            match connect_res {
                Ok(()) => {
                    backoff_ms = 10;
                    // Immediately create & swap replacement instance BEFORE sending `connected`.
                    let replacement = loop {
                        if stop.is_cancelled() {
                            return;
                        }
                        match create_user_only_named_pipe(&pipe_name, false, &sd) {
                            Ok(inst) => break inst,
                            Err(err) => {
                                tracing::warn!(
                                    error = %err,
                                    backoff_ms,
                                    "transient NamedPipe replacement create error; backing off"
                                );
                                tokio::select! {
                                    biased;
                                    () = stop.cancelled() => return,
                                    () = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                                }
                                backoff_ms = next_backoff_ms(backoff_ms);
                            }
                        }
                    };
                    let connected = std::mem::replace(&mut current, replacement);
                    if tx.send(connected).await.is_err() {
                        return;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        backoff_ms,
                        "transient NamedPipe connect error; rotating instance with backoff"
                    );
                    tokio::select! {
                        biased;
                        () = stop.cancelled() => return,
                        () = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                    }
                    backoff_ms = next_backoff_ms(backoff_ms);
                    if let Ok(fresh) = create_user_only_named_pipe(&pipe_name, false, &sd) {
                        current = fresh;
                    }
                }
            }
        }
    }

    impl Listener for NamedPipeListener {
        type Io = NamedPipeServer;
        type Addr = ();

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            match self.rx.recv().await {
                Some(io) => (io, ()),
                None => std::future::pending().await,
            }
        }

        fn local_addr(&self) -> io::Result<Self::Addr> {
            Ok(())
        }
    }

    const fn next_backoff_ms(cur: u64) -> u64 {
        match cur {
            0..=10 => 50,
            11..=50 => 200,
            _ => 500,
        }
    }
}

#[cfg(unix)]
mod unix_sock {
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    use axum::serve::Listener;
    use tokio::net::{UnixListener, UnixStream};

    use crate::error::IpcError;

    pub struct UnixIpcListener {
        inner: UnixListener,
    }

    impl UnixIpcListener {
        pub fn bind(sock_path: &Path) -> Result<Self, IpcError> {
            dm_platform::ensure_private_socket_dir(sock_path)?;
            if sock_path.exists() {
                let _ = std::fs::remove_file(sock_path);
            }
            let inner = UnixListener::bind(sock_path)?;
            dm_platform::restrict_unix_socket_mode(sock_path)?;
            Ok(Self { inner })
        }
    }

    impl Listener for UnixIpcListener {
        type Io = UnixStream;
        type Addr = ();

        async fn accept(&mut self) -> (Self::Io, Self::Addr) {
            let mut backoff_ms: u64 = 10;
            loop {
                match self.inner.accept().await {
                    Ok((stream, _)) => return (stream, ()),
                    Err(err) => {
                        tracing::warn!(error = %err, backoff_ms, "transient UDS accept error");
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                        backoff_ms = (backoff_ms * 2).min(500);
                    }
                }
            }
        }

        fn local_addr(&self) -> io::Result<Self::Addr> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod state_list_tests {
    use super::*;

    #[test]
    fn one_state_or_a_list_or_none() {
        let parsed = |raw: &str| parse_state_list(raw).map_err(|e| e.envelope.error.message);
        assert_eq!(parsed(""), Ok(Vec::new()));
        assert_eq!(parsed("Running"), Ok(vec![DownloadState::Running]));
        assert_eq!(
            parsed("queued,Running,awaiting_refresh,QUEUED"),
            Ok(vec![
                DownloadState::Queued,
                DownloadState::Running,
                DownloadState::AwaitingRefresh,
            ])
        );
        for (raw, unknown) in [
            ("Sleeping", "Sleeping"),
            ("Running,x", "x"),
            ("Running,", ""),
        ] {
            assert_eq!(parsed(raw), Err(format!("unknown state `{unknown}`")));
        }
    }
}
