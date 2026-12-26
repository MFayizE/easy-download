//! Complete Native Messaging protocol v1 session router, daemon adoption, hand-off safety,
//! side-config trust verification (`start_daemon`), and single-WS event bridge (Milestone 3.2).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dm_ipc::{EventStream, IpcClient, IpcError};
use dm_platform::AppDirs;
use dm_protocol::Redacted;
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    EnqueueRequest, EnqueueResponse, HealthResponse, ListDownloadsResponse, ListFilter,
    MediaEnqueueRequest, MediaInspectRequest, MediaInspectResponse, RefreshRequest,
    RefreshResponse, RefreshVerificationMethod, SettingsView, StreamEnqueueRequest,
    StreamInspectRequest, StreamInspectResponse, StreamKind,
};
use serde::Deserialize;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;
use url::Url;

use crate::frame::{self, FrameError, MAX_IN, MAX_OUT};
use crate::protocol::{
    AbortOk, Accepted, AffectedOk, AttentionEvent, AttentionItem, ClientKind, ConfirmOk,
    DaemonInfo, DaemonState, DaemonStateEvent, DedupInfo, DrmStatus, Embed, EmptyOk,
    EnqueueMediaOk, EnqueueOk, EnqueueStreamOk, ErrorCode, ErrorFrame, ExpectedFile, HelloOk,
    InspectMediaOk, InspectMediaOptionOut, InspectStreamOk, ListAttentionOk, Match, MediaItem,
    NATIVE_PROTOCOL_VERSION, RefreshOk, Rejected, Request, Source, StartDaemonOk, StatusOk,
    StreamAudioOut, StreamItem, StreamVariantOut, SummaryEvent, VerifiedBy, parse_request,
    to_frame_bytes, validate_inspect_stream, validate_refresh,
};
use crate::sanitize;

/// Host crate version reported in `hello`.
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Maximum concurrent in-flight requests per host session.
pub const MAX_IN_FLIGHT: usize = 8;
/// Maximum `enqueue` requests per second (token bucket).
pub const ENQUEUE_RATE_PER_SEC: f64 = 20.0;
/// Maximum burst size for the `enqueue` token bucket.
pub const ENQUEUE_BURST: f64 = 20.0;
/// Maximum items per `list_attention` page (mathematically bounded `<= 360 KiB << 512 KiB MAX_OUT`).
pub const MAX_ATTENTION_PAGE: u32 = 40;
/// Maximum attention items inside unsolicited `attention` events.
pub const MAX_ATTENTION_EVENT_ITEMS: usize = 5;
/// Maximum serialized byte size of unsolicited `summary` / `attention` event frames.
pub const MAX_EVENT_FRAME_BYTES: usize = 64 * 1024;
/// Maximum allowed `downdeck-native-host.json` side-config file size.
pub const MAX_SIDE_CONFIG_BYTES: u64 = 4096;
/// Maximum qualities and audio tracks listed by `inspect_stream`.
pub const MAX_STREAM_CHOICES: usize = 64;
/// Maximum characters of one site-supplied text in an `inspect_stream` reply.
pub const MAX_STREAM_TEXT_CHARS: usize = 200;
/// Connect / probe timeout for `hello`'s daemon check.
pub const HELLO_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
/// How long an intercept `enqueue` waits for the scheduler to pick up the new download. The daemon
/// stores every download as `Queued` and starts it a moment later; only a download that is still
/// `Queued` after this time has no free place. The extension waits `1.5 s` for the whole reply.
pub const FIRST_STATE_LIMIT: Duration = Duration::from_millis(500);
/// Pause between two looks at that state.
const FIRST_STATE_INTERVAL: Duration = Duration::from_millis(25);
/// Maximum poll duration after `start_daemon` spawns `downdeck-daemon`.
pub const START_DAEMON_POLL_LIMIT: Duration = Duration::from_secs(3);

/// Boxed `Send` future alias (keeps `dm-native-host` free of `async-trait`).
pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How a session terminated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEnd {
    /// Browser closed stdin cleanly (all uncommitted intercept hand-offs aborted).
    Eof,
    /// Framing was lost; host wrote one final error frame and must exit with code `4`.
    Fatal(FrameError),
}

/// Abstract stream of daemon `/v1/events` messages.
pub trait EventFeed: Send {
    fn next_event(&mut self) -> BoxFut<'_, Result<Option<DownloadEvent>, IpcError>>;
}

impl EventFeed for EventStream {
    fn next_event(&mut self) -> BoxFut<'_, Result<Option<DownloadEvent>, IpcError>> {
        Box::pin(async move { EventStream::next_event(self).await })
    }
}

/// Abstract daemon client surface (production [`LocalDaemonApi`] or unit-test mock).
pub trait DaemonApi: Send + Sync {
    fn health(&self) -> BoxFut<'_, Result<HealthResponse, IpcError>>;
    fn stats(&self) -> BoxFut<'_, Result<DownloadStatsResponse, IpcError>>;
    fn get_settings(&self) -> BoxFut<'_, Result<SettingsView, IpcError>>;
    fn enqueue(&self, req: &EnqueueRequest) -> BoxFut<'_, Result<EnqueueResponse, IpcError>>;
    fn get_download(&self, id: &str) -> BoxFut<'_, Result<DownloadDetail, IpcError>>;
    fn list_attention(
        &self,
        limit: u32,
        cursor: Option<&str>,
    ) -> BoxFut<'_, Result<ListDownloadsResponse, IpcError>>;
    fn cancel(&self, id: &str, delete_partial: bool) -> BoxFut<'_, Result<(), IpcError>>;
    fn delete_download(&self, id: &str, delete_file: bool) -> BoxFut<'_, Result<(), IpcError>>;
    fn refresh(
        &self,
        id: &str,
        req: &RefreshRequest,
    ) -> BoxFut<'_, Result<RefreshResponse, IpcError>>;
    /// Native inspection; the daemon starts no other program for it.
    fn inspect_stream(
        &self,
        req: &StreamInspectRequest,
    ) -> BoxFut<'_, Result<StreamInspectResponse, IpcError>>;
    fn enqueue_stream(
        &self,
        req: &StreamEnqueueRequest,
    ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>>;
    fn enqueue_media(
        &self,
        req: &MediaEnqueueRequest,
    ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>>;
    fn inspect_media(
        &self,
        req: &MediaInspectRequest,
    ) -> BoxFut<'_, Result<MediaInspectResponse, IpcError>>;
    fn pause_all(&self) -> BoxFut<'_, Result<u32, IpcError>>;
    fn resume_all(&self, restart_from_zero: bool) -> BoxFut<'_, Result<u32, IpcError>>;
    fn subscribe_events(
        &self,
        interval_ms: u64,
    ) -> BoxFut<'_, Result<Box<dyn EventFeed>, IpcError>>;
    fn start_daemon(&self) -> BoxFut<'_, Result<DaemonState, ErrorCode>>;
    /// Starts the desktop app in the tray, where it asks for the folder of a browser download. A
    /// running app ignores this.
    fn open_app(&self) {}
}

/// Side-by-side `downdeck-native-host.json` configuration schema (P5 trust boundary).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SideConfig {
    schema: u32,
    daemon_exe: String,
}

/// Validates side-by-side `downdeck-native-host.json` strictly per Phase 3 P5 rules and returns the
/// canonicalized `downdeck-daemon` executable path.
pub fn load_verified_daemon_exe(config_path: &Path) -> Result<PathBuf, ErrorCode> {
    let meta = std::fs::symlink_metadata(config_path).map_err(|_| ErrorCode::Internal)?;
    if meta.file_type().is_symlink() {
        return Err(ErrorCode::Internal);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let euid = dm_platform::current_euid();
        if meta.uid() != euid || (meta.mode() & 0o022) != 0 {
            return Err(ErrorCode::Internal);
        }
        if let Some(parent) = config_path.parent() {
            let pmeta = std::fs::symlink_metadata(parent).map_err(|_| ErrorCode::Internal)?;
            if pmeta.uid() != euid || (pmeta.mode() & 0o022) != 0 {
                return Err(ErrorCode::Internal);
            }
        }
    }
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_SIDE_CONFIG_BYTES {
        return Err(ErrorCode::Internal);
    }

    let raw = std::fs::read(config_path).map_err(|_| ErrorCode::Internal)?;
    if raw.len() as u64 > MAX_SIDE_CONFIG_BYTES {
        return Err(ErrorCode::Internal);
    }
    std::str::from_utf8(&raw).map_err(|_| ErrorCode::Internal)?;
    frame::reject_duplicate_keys(&raw).map_err(|_| ErrorCode::Internal)?;
    let cfg: SideConfig = serde_json::from_slice(&raw).map_err(|_| ErrorCode::Internal)?;
    if cfg.schema != 1 {
        return Err(ErrorCode::Internal);
    }
    let daemon_path = Path::new(&cfg.daemon_exe);
    if !daemon_path.is_absolute() {
        return Err(ErrorCode::Internal);
    }
    let canonical = std::fs::canonicalize(daemon_path).map_err(|_| ErrorCode::Internal)?;
    if !canonical.is_file() {
        return Err(ErrorCode::Internal);
    }
    let expected_name = if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    };
    let actual_name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if actual_name != expected_name {
        return Err(ErrorCode::Internal);
    }
    Ok(canonical)
}

/// Production [`DaemonApi`] backed by `dm_ipc::IpcClient` over OS-secured local IPC.
pub struct LocalDaemonApi {
    dirs: AppDirs,
    side_config_path: Option<PathBuf>,
    client: Mutex<Option<IpcClient>>,
}

impl LocalDaemonApi {
    #[must_use]
    pub fn new(dirs: AppDirs, side_config_path: Option<PathBuf>) -> Self {
        Self {
            dirs,
            side_config_path,
            client: Mutex::new(None),
        }
    }

    /// Resolves `AppDirs` and side-config strictly from `current_exe()` (zero CLI args).
    pub fn from_current_exe() -> Result<Self, ErrorCode> {
        let exe = std::env::current_exe().map_err(|_| ErrorCode::Internal)?;
        let exe_dir = exe.parent().ok_or(ErrorCode::Internal)?;
        // `resolve_app_dirs` takes the full executable path (it calls `.parent()` internally).
        let dirs =
            dm_platform::resolve_app_dirs(None, Some(&exe)).map_err(|_| ErrorCode::Internal)?;
        let side_config_path = Some(exe_dir.join("downdeck-native-host.json"));
        Ok(Self::new(dirs, side_config_path))
    }

    fn get_or_open_client(&self) -> Result<IpcClient, IpcError> {
        if let Ok(guard) = self.client.lock()
            && let Some(c) = guard.as_ref()
        {
            return Ok(c.clone());
        }
        let fresh = IpcClient::from_app_dirs(&self.dirs)?;
        if let Ok(mut guard) = self.client.lock() {
            *guard = Some(fresh.clone());
        }
        Ok(fresh)
    }

    fn clear_cached_client_if_transport_err(&self, err: &IpcError) {
        if matches!(
            err,
            IpcError::DaemonUnavailable(_) | IpcError::Unauthorized(_) | IpcError::Protocol(_)
        ) && let Ok(mut guard) = self.client.lock()
        {
            *guard = None;
        }
    }

    async fn call<T, F, Fut>(&self, op: F) -> Result<T, IpcError>
    where
        F: FnOnce(IpcClient) -> Fut,
        Fut: Future<Output = Result<T, IpcError>>,
    {
        let client = self.get_or_open_client()?;
        let res = op(client).await;
        if let Err(ref err) = res {
            self.clear_cached_client_if_transport_err(err);
        }
        res
    }
}

impl DaemonApi for LocalDaemonApi {
    fn health(&self) -> BoxFut<'_, Result<HealthResponse, IpcError>> {
        Box::pin(async move {
            tokio::time::timeout(
                HELLO_PROBE_TIMEOUT,
                self.call(|c| async move { c.health().await }),
            )
            .await
            .map_err(|_| IpcError::DaemonUnavailable("timeout".to_owned()))?
        })
    }

    fn stats(&self) -> BoxFut<'_, Result<DownloadStatsResponse, IpcError>> {
        Box::pin(self.call(|c| async move { c.stats().await }))
    }

    fn get_settings(&self) -> BoxFut<'_, Result<SettingsView, IpcError>> {
        Box::pin(self.call(|c| async move { c.get_settings().await }))
    }

    fn enqueue(&self, req: &EnqueueRequest) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.enqueue(&req).await }))
    }

    fn get_download(&self, id: &str) -> BoxFut<'_, Result<DownloadDetail, IpcError>> {
        let id = id.to_owned();
        Box::pin(self.call(move |c| async move { c.get_download(&id).await }))
    }

    fn list_attention(
        &self,
        limit: u32,
        cursor: Option<&str>,
    ) -> BoxFut<'_, Result<ListDownloadsResponse, IpcError>> {
        let cursor = cursor.map(str::to_owned);
        Box::pin(self.call(move |c| async move {
            let filter = ListFilter {
                states: vec![DownloadState::AwaitingRefresh],
                ..ListFilter::default()
            };
            c.list_downloads(&filter, Some(limit), cursor.as_deref())
                .await
        }))
    }

    fn cancel(&self, id: &str, delete_partial: bool) -> BoxFut<'_, Result<(), IpcError>> {
        let id = id.to_owned();
        Box::pin(
            self.call(
                move |c| async move { c.cancel(&id, CancelRequest { delete_partial }).await },
            ),
        )
    }

    fn delete_download(&self, id: &str, delete_file: bool) -> BoxFut<'_, Result<(), IpcError>> {
        let id = id.to_owned();
        Box::pin(self.call(move |c| async move { c.delete_download(&id, delete_file).await }))
    }

    fn refresh(
        &self,
        id: &str,
        req: &RefreshRequest,
    ) -> BoxFut<'_, Result<RefreshResponse, IpcError>> {
        let id = id.to_owned();
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.refresh(&id, &req).await }))
    }

    fn inspect_stream(
        &self,
        req: &StreamInspectRequest,
    ) -> BoxFut<'_, Result<StreamInspectResponse, IpcError>> {
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.inspect_stream(&req).await }))
    }

    fn enqueue_stream(
        &self,
        req: &StreamEnqueueRequest,
    ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.enqueue_stream(&req).await }))
    }

    fn enqueue_media(
        &self,
        req: &MediaEnqueueRequest,
    ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.enqueue_media(&req).await }))
    }

    fn inspect_media(
        &self,
        req: &MediaInspectRequest,
    ) -> BoxFut<'_, Result<MediaInspectResponse, IpcError>> {
        let req = req.clone();
        Box::pin(self.call(move |c| async move { c.inspect_media(&req).await }))
    }

    fn pause_all(&self) -> BoxFut<'_, Result<u32, IpcError>> {
        Box::pin(self.call(|c| async move { c.pause_all().await }))
    }

    fn resume_all(&self, restart_from_zero: bool) -> BoxFut<'_, Result<u32, IpcError>> {
        Box::pin(self.call(move |c| async move { c.resume_all(restart_from_zero).await }))
    }

    fn subscribe_events(
        &self,
        interval_ms: u64,
    ) -> BoxFut<'_, Result<Box<dyn EventFeed>, IpcError>> {
        Box::pin(async move {
            let stream = self
                .call(|c| async move { c.subscribe_events(Some(interval_ms)).await })
                .await?;
            Ok(Box::new(stream) as Box<dyn EventFeed>)
        })
    }

    fn start_daemon(&self) -> BoxFut<'_, Result<DaemonState, ErrorCode>> {
        Box::pin(async move {
            // If already reachable, adopt without spawning.
            if self.health().await.is_ok() {
                return Ok(DaemonState::Online);
            }
            let Some(cfg_path) = self.side_config_path.as_deref() else {
                return Err(ErrorCode::Internal);
            };
            let exe = load_verified_daemon_exe(cfg_path)?;
            let mut args: Vec<std::ffi::OsString> = Vec::new();
            if let dm_platform::AppMode::Portable(ref portable_root) = self.dirs.mode {
                args.push("--portable".into());
                args.push(portable_root.clone().into_os_string());
            }
            dm_platform::spawn_detached_background(&exe, &args).map_err(|_| ErrorCode::Internal)?;

            let deadline = Instant::now() + START_DAEMON_POLL_LIMIT;
            let mut delay = Duration::from_millis(75);
            while Instant::now() < deadline {
                tokio::time::sleep(delay).await;
                if self.health().await.is_ok() {
                    return Ok(DaemonState::Online);
                }
                delay = (delay * 2).min(Duration::from_millis(400));
            }
            Ok(DaemonState::Offline)
        })
    }

    fn open_app(&self) {
        let Some(daemon) = self
            .side_config_path
            .as_deref()
            .and_then(|config| load_verified_daemon_exe(config).ok())
        else {
            return;
        };
        let app = app_beside(&daemon);
        if !app.is_file() {
            return;
        }
        let mut args: Vec<std::ffi::OsString> = vec!["--background".into()];
        if let dm_platform::AppMode::Portable(ref portable_root) = self.dirs.mode {
            args.push("--portable".into());
            args.push(portable_root.clone().into_os_string());
        }
        let _ = dm_platform::spawn_detached_background(&app, &args);
    }
}

/// The desktop app in the folder of the daemon. The web view does not accept the `\\?\` form of
/// a canonical Windows path.
fn app_beside(daemon: &Path) -> PathBuf {
    let app = daemon.with_file_name(format!("downdeck-desktop{}", std::env::consts::EXE_SUFFIX));
    app.to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .filter(|path| !path.starts_with("UNC"))
        .map_or_else(|| app.clone(), PathBuf::from)
}

/// Simple token bucket rate limiter for `enqueue` requests (`20/s`).
struct TokenBucket {
    tokens: f64,
    last_refill: Instant,
    rate_per_sec: f64,
    capacity: f64,
}

impl TokenBucket {
    fn new(rate_per_sec: f64, capacity: f64) -> Self {
        Self {
            tokens: capacity,
            last_refill: Instant::now(),
            rate_per_sec,
            capacity,
        }
    }

    fn try_take(&mut self) -> bool {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        self.last_refill = now;
        self.tokens = (self.tokens + elapsed * self.rate_per_sec).min(self.capacity);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct SessionState {
    api: Arc<dyn DaemonApi>,
    out_tx: mpsc::Sender<Vec<u8>>,
    client_kind: Mutex<ClientKind>,
    /// Each with what the browser reported about its file.
    uncommitted_handoffs: Mutex<HashMap<String, ExpectedFile>>,
    enqueue_limiter: Mutex<TokenBucket>,
    event_task: Mutex<Option<JoinHandle<()>>>,
    /// Once is enough: a user who quits the app does not get it back with the next download.
    app_opened: AtomicBool,
}

impl SessionState {
    fn open_app_once(&self) {
        if !self.app_opened.swap(true, Ordering::SeqCst) {
            self.api.open_app();
        }
    }

    async fn send_json<T: serde::Serialize>(&self, value: &T) -> Result<(), FrameError> {
        let bytes = to_frame_bytes(value).map_err(|_| FrameError::InvalidJson)?;
        if bytes.len() > MAX_OUT {
            return Err(FrameError::OutTooLarge);
        }
        self.out_tx
            .send(bytes)
            .await
            .map_err(|_| FrameError::Io(io::ErrorKind::BrokenPipe))
    }

    async fn send_err(&self, rid: Option<u32>, code: ErrorCode) -> Result<(), FrameError> {
        self.send_json(&ErrorFrame::new(rid, code)).await
    }

    async fn send_daemon_err(&self, rid: u32, err: &IpcError) -> Result<(), FrameError> {
        match err {
            IpcError::DaemonUnavailable(_)
            | IpcError::Unauthorized(_)
            | IpcError::Protocol(_)
            | IpcError::Io(_)
            | IpcError::Platform(_) => self.send_err(Some(rid), ErrorCode::DaemonOffline).await,
            IpcError::Api { status, code, .. } => {
                let mut frame = ErrorFrame::new(Some(rid), ErrorCode::DaemonError);
                frame.error.http = Some(*status);
                frame.error.daemon_code = Some(format!("{code:?}"));
                self.send_json(&frame).await
            }
        }
    }

    async fn handle_request(&self, req: Request) -> Result<(), FrameError> {
        match req {
            Request::Hello { rid, client, .. } => self.handle_hello(rid, client).await,
            Request::Status { rid, .. } => self.handle_status(rid).await,
            Request::Enqueue {
                rid,
                source,
                start_paused,
                items,
                ..
            } => self.handle_enqueue(rid, source, start_paused, items).await,
            Request::Confirm {
                rid, id, commit, ..
            } => self.handle_confirm(rid, &id, commit.unwrap_or(false)).await,
            Request::AbortHandoff { rid, id, .. } => self.handle_abort_handoff(rid, &id).await,
            Request::ListAttention { rid, cursor, .. } => {
                self.handle_list_attention(rid, cursor.as_deref()).await
            }
            Request::Refresh {
                rid,
                id,
                new_url,
                referrer,
                headers,
                consent,
                ..
            } => {
                self.handle_refresh(
                    rid,
                    &id,
                    &new_url,
                    referrer.as_deref(),
                    headers.as_ref(),
                    consent,
                )
                .await
            }
            Request::PauseAll { rid, .. } => self.handle_pause_all(rid).await,
            Request::ResumeAll { rid, .. } => self.handle_resume_all(rid).await,
            Request::Subscribe { rid, .. } => self.handle_subscribe(rid).await,
            Request::Unsubscribe { rid, .. } => self.handle_unsubscribe(rid).await,
            Request::StartDaemon { rid, .. } => self.handle_start_daemon(rid).await,
            req @ (Request::InspectStream { .. }
            | Request::EnqueueStream { .. }
            | Request::InspectMedia { .. }
            | Request::EnqueueMedia { .. }) => self.handle_video_request(req).await,
        }
    }

    /// The requests about streams and video pages.
    async fn handle_video_request(&self, req: Request) -> Result<(), FrameError> {
        match req {
            Request::EnqueueStream {
                rid,
                url,
                referrer,
                headers,
                consent,
                variant_id,
                audio_id,
                filename,
                dest_dir,
                source_title,
                ..
            } => {
                let item = StreamItem {
                    url,
                    referrer,
                    headers,
                    consent,
                    variant_id,
                    audio_id,
                    filename,
                    dest_dir,
                    source_title,
                };
                self.handle_enqueue_stream(rid, &item).await
            }
            Request::InspectMedia { rid, url, .. } => self.handle_inspect_media(rid, &url).await,
            Request::EnqueueMedia {
                rid,
                url,
                filename,
                source_title,
                dest_dir,
                format_selector,
                allow_playlist,
                embed_subtitles,
                embed_chapters,
                embed_thumbnail,
                ..
            } => {
                let item = MediaItem {
                    url,
                    filename,
                    source_title,
                    dest_dir,
                    format_selector,
                    allow_playlist,
                    embed: Embed {
                        subtitles: embed_subtitles,
                        chapters: embed_chapters,
                        thumbnail: embed_thumbnail,
                    },
                };
                self.handle_enqueue_media(rid, &item).await
            }
            Request::InspectStream {
                rid,
                url,
                referrer,
                headers,
                consent,
                ..
            } => {
                self.handle_inspect_stream(
                    rid,
                    &url,
                    referrer.as_deref(),
                    headers.as_ref(),
                    consent,
                )
                .await
            }
            other => {
                let code = ErrorCode::InvalidRequest;
                self.send_err(Some(other.rid()), code).await
            }
        }
    }

    async fn handle_hello(
        &self,
        rid: u32,
        client: crate::protocol::ClientInfo,
    ) -> Result<(), FrameError> {
        if let Ok(mut k) = self.client_kind.lock() {
            *k = client.kind;
        }
        let daemon = match self.api.health().await {
            Ok(h) => DaemonInfo {
                state: DaemonState::Online,
                version: Some(h.daemon_version),
                portable: Some(h.portable),
            },
            Err(_) => DaemonInfo {
                state: DaemonState::Offline,
                version: None,
                portable: None,
            },
        };
        self.send_json(&HelloOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            host_version: HOST_VERSION,
            native_protocol_version: NATIVE_PROTOCOL_VERSION,
            api_version: dm_protocol::API_VERSION,
            daemon,
        })
        .await
    }

    async fn handle_pause_all(&self, rid: u32) -> Result<(), FrameError> {
        match self.api.pause_all().await {
            Ok(affected) => {
                self.send_json(&AffectedOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    affected,
                })
                .await
            }
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_resume_all(&self, rid: u32) -> Result<(), FrameError> {
        match self.api.resume_all(false).await {
            Ok(affected) => {
                self.send_json(&AffectedOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    affected,
                })
                .await
            }
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_start_daemon(&self, rid: u32) -> Result<(), FrameError> {
        match self.api.start_daemon().await {
            Ok(state) => {
                self.send_json(&StartDaemonOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    state,
                })
                .await
            }
            Err(code) => self.send_err(Some(rid), code).await,
        }
    }

    async fn handle_status(&self, rid: u32) -> Result<(), FrameError> {
        let health = match self.api.health().await {
            Ok(h) => h,
            Err(err) => return self.send_daemon_err(rid, &err).await,
        };
        let stats = match self.api.stats().await {
            Ok(s) => s,
            Err(err) => return self.send_daemon_err(rid, &err).await,
        };
        let max_concurrent = self
            .api
            .get_settings()
            .await
            .ok()
            .map(|s| u32::from(s.max_concurrent_downloads));
        let awaiting_refresh = stats
            .counts_by_state
            .get("AwaitingRefresh")
            .copied()
            .unwrap_or(0);
        self.send_json(&StatusOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            active_downloads: health.active_downloads,
            queued: u32::try_from(stats.queued).unwrap_or(u32::MAX),
            global_bps: stats.global_bps,
            awaiting_refresh: u32::try_from(awaiting_refresh).unwrap_or(u32::MAX),
            max_concurrent,
        })
        .await
    }

    async fn check_intercept_capacity(&self) -> Result<(), (Option<IpcError>, Option<ErrorCode>)> {
        let health = self.api.health().await.map_err(|e| (Some(e), None))?;
        let settings = self.api.get_settings().await.map_err(|e| (Some(e), None))?;
        if health.active_downloads >= u32::from(settings.max_concurrent_downloads) {
            return Err((None, Some(ErrorCode::QueueFull)));
        }
        Ok(())
    }

    /// State of a new download once the scheduler has seen it, see [`FIRST_STATE_LIMIT`].
    async fn first_state(&self, id: &str, stored: DownloadState) -> (DownloadState, u64) {
        let deadline = tokio::time::Instant::now() + FIRST_STATE_LIMIT;
        while stored == DownloadState::Queued && tokio::time::Instant::now() < deadline {
            match self.api.get_download(id).await {
                Ok(d) if d.summary.state != DownloadState::Queued => {
                    return (d.summary.state, d.summary.downloaded_bytes);
                }
                Ok(_) => tokio::time::sleep(FIRST_STATE_INTERVAL).await,
                Err(_) => break,
            }
        }
        (stored, 0)
    }

    fn client_tag(&self) -> &'static str {
        match self.client_kind.lock().map_or(ClientKind::Chrome, |g| *g) {
            ClientKind::Chrome => "browser:chrome",
            ClientKind::Firefox => "browser:firefox",
        }
    }

    async fn handle_enqueue(
        &self,
        rid: u32,
        source: Source,
        start_paused: Option<bool>,
        items: Vec<crate::protocol::Item>,
    ) -> Result<(), FrameError> {
        let allowed = self.enqueue_limiter.lock().is_ok_and(|mut b| b.try_take());
        if !allowed {
            return self.send_err(Some(rid), ErrorCode::RateLimited).await;
        }

        // Pre-check concurrency ceiling for interactive browser intercepts BEFORE creating jobs.
        if source == Source::Intercept
            && let Err((ipc_err, code)) = self.check_intercept_capacity().await
        {
            return match (ipc_err, code) {
                (Some(err), _) => self.send_daemon_err(rid, &err).await,
                (_, Some(c)) => self.send_err(Some(rid), c).await,
                _ => self.send_err(Some(rid), ErrorCode::Internal).await,
            };
        }

        let client_tag = self.client_tag();
        let paused = if source == Source::Intercept {
            false
        } else {
            start_paused.unwrap_or(false)
        };

        let mut accepted = Vec::new();
        let mut rejected = Vec::new();
        let mut dropped_headers = 0u32;

        for (idx, item) in items.into_iter().enumerate() {
            let index = u32::try_from(idx).unwrap_or(u32::MAX);
            let valid = match item.validate() {
                Ok(v) => v,
                Err(code) => {
                    rejected.push(Rejected { index, code });
                    continue;
                }
            };
            dropped_headers = dropped_headers.saturating_add(valid.dropped_headers);
            let expected = valid.expected.clone();
            let req = build_enqueue_request(valid, client_tag, paused);
            match self.api.enqueue(&req).await {
                Ok(resp) => {
                    if source == Source::Intercept
                        && let Ok(mut map) = self.uncommitted_handoffs.lock()
                    {
                        map.insert(resp.id.clone(), expected);
                    }
                    let (state, bytes) = if source == Source::Intercept {
                        self.first_state(&resp.id, resp.state).await
                    } else {
                        (resp.state, 0)
                    };
                    accepted.push(Accepted {
                        index,
                        id: resp.id,
                        state: format!("{state:?}"),
                        committable: is_committable(state, bytes),
                        dedup: resp.dedup_warning.map(|d| DedupInfo {
                            existing_id: d.existing_id,
                            kind: d.match_kind,
                        }),
                    });
                }
                Err(IpcError::DaemonUnavailable(_) | IpcError::Unauthorized(_)) => {
                    return self.send_err(Some(rid), ErrorCode::DaemonOffline).await;
                }
                Err(_) => rejected.push(Rejected {
                    index,
                    code: ErrorCode::DaemonError,
                }),
            }
        }

        if !accepted.is_empty() {
            self.open_app_once();
        }
        self.send_json(&EnqueueOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            accepted,
            rejected,
            dropped_headers,
        })
        .await
    }

    async fn handle_confirm(&self, rid: u32, id: &str, commit: bool) -> Result<(), FrameError> {
        let detail = match self.api.get_download(id).await {
            Ok(d) => d,
            Err(err) => return self.send_daemon_err(rid, &err).await,
        };
        let matches = self
            .uncommitted_handoffs
            .lock()
            .ok()
            .and_then(|map| map.get(id).cloned())
            .unwrap_or_default()
            .compare(detail.summary.total_bytes, detail.content_type.as_deref());
        let committable = is_committable(detail.summary.state, detail.summary.downloaded_bytes);
        let committed = commit
            && committable
            && matches != Match::No
            && self
                .uncommitted_handoffs
                .lock()
                .is_ok_and(|mut map| map.remove(id).is_some());
        self.send_json(&ConfirmOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            state: format!("{:?}", detail.summary.state),
            downloaded_bytes: detail.summary.downloaded_bytes,
            committable,
            committed,
            matches,
        })
        .await
    }

    async fn handle_abort_handoff(&self, rid: u32, id: &str) -> Result<(), FrameError> {
        let owned = self
            .uncommitted_handoffs
            .lock()
            .ok()
            .and_then(|mut map| map.remove(id));
        let Some(expected) = owned else {
            return self.send_err(Some(rid), ErrorCode::NotAbortable).await;
        };
        if let Err(err) = self.api.cancel(id, true).await {
            // `409 Conflict` means already terminal; still proceed to delete history row & partial.
            if !matches!(err, IpcError::Api { status: 409, .. }) {
                if is_transient_ipc_err(&err)
                    && let Ok(mut map) = self.uncommitted_handoffs.lock()
                {
                    map.insert(id.to_owned(), expected);
                }
                return self.send_daemon_err(rid, &err).await;
            }
        }
        if let Err(err) = self.api.delete_download(id, true).await {
            if is_transient_ipc_err(&err)
                && let Ok(mut map) = self.uncommitted_handoffs.lock()
            {
                map.insert(id.to_owned(), expected);
            }
            return self.send_daemon_err(rid, &err).await;
        }
        self.send_json(&AbortOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            aborted: true,
        })
        .await
    }

    async fn handle_list_attention(
        &self,
        rid: u32,
        cursor: Option<&str>,
    ) -> Result<(), FrameError> {
        let page = match self.api.list_attention(MAX_ATTENTION_PAGE, cursor).await {
            Ok(p) => p,
            Err(err) => return self.send_daemon_err(rid, &err).await,
        };
        let now = unix_now_secs();
        let mut items: Vec<AttentionItem> = Vec::with_capacity(page.items.len());
        for s in page.items {
            items.push(resolve_attention_item(&self.api, s, now).await);
        }
        let resp = ListAttentionOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
            items,
            // Preserve the daemon's opaque `next_cursor` verbatim (never substitute an item id).
            next_cursor: page.next_cursor,
        };
        let bytes = to_frame_bytes(&resp).map_err(|_| FrameError::InvalidJson)?;
        if bytes.len() > MAX_OUT {
            return self.send_err(Some(rid), ErrorCode::FrameTooLarge).await;
        }
        self.out_tx
            .send(bytes)
            .await
            .map_err(|_| FrameError::Io(io::ErrorKind::BrokenPipe))
    }

    async fn handle_refresh(
        &self,
        rid: u32,
        id: &str,
        new_url: &str,
        referrer: Option<&str>,
        headers: Option<&BTreeMap<String, String>>,
        consent: crate::protocol::Consent,
    ) -> Result<(), FrameError> {
        let valid = match validate_refresh(id, new_url, referrer, headers, consent) {
            Ok(v) => v,
            Err(code) => return self.send_err(Some(rid), code).await,
        };
        let req = RefreshRequest {
            new_url: valid.new_url,
            referrer_url: valid.referrer,
            headers: valid
                .headers
                .into_iter()
                .map(|(k, v)| (k, Redacted::new(v)))
                .collect(),
        };
        match self.api.refresh(&valid.id, &req).await {
            Ok(resp) => {
                let verified_by = match resp.verified_by {
                    RefreshVerificationMethod::Etag => VerifiedBy::Etag,
                    RefreshVerificationMethod::Block0Blake3 => VerifiedBy::Block0Blake3,
                    RefreshVerificationMethod::RestartFromZero => VerifiedBy::RestartFromZero,
                };
                self.send_json(&RefreshOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    verified_by,
                    state: format!("{:?}", resp.state),
                })
                .await
            }
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_inspect_stream(
        &self,
        rid: u32,
        url: &str,
        referrer: Option<&str>,
        headers: Option<&BTreeMap<String, String>>,
        consent: crate::protocol::Consent,
    ) -> Result<(), FrameError> {
        let valid = match validate_inspect_stream(url, referrer, headers, consent) {
            Ok(v) => v,
            Err(code) => return self.send_err(Some(rid), code).await,
        };
        let req = StreamInspectRequest {
            url: valid.url,
            referrer_url: valid.referrer,
            headers: redacted_headers(valid.headers),
            proxy: None,
            allow_private_network: false,
        };
        match self.api.inspect_stream(&req).await {
            Ok(resp) => self.send_json(&inspection_reply(rid, resp)).await,
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    /// An extension may choose a folder only inside the user's own download folder. The daemon is
    /// given the folder that was checked, with every link on the way already followed. `false`:
    /// refused, and the extension has been told.
    async fn confine_folder(
        &self,
        rid: u32,
        folder: &mut Option<PathBuf>,
    ) -> Result<bool, FrameError> {
        let Some(wanted) = folder else {
            return Ok(true);
        };
        let settings = match self.api.get_settings().await {
            Ok(settings) => settings,
            Err(err) => return self.send_daemon_err(rid, &err).await.map(|()| false),
        };
        let root = Path::new(&settings.default_dest_dir);
        if let Ok(resolved) = sanitize::resolve_inside_folder(wanted, root) {
            *wanted = resolved;
            return Ok(true);
        }
        let code = ErrorCode::InvalidRequest;
        self.send_err(Some(rid), code).await.map(|()| false)
    }

    async fn handle_enqueue_stream(&self, rid: u32, item: &StreamItem) -> Result<(), FrameError> {
        let allowed = self.enqueue_limiter.lock().is_ok_and(|mut b| b.try_take());
        if !allowed {
            return self.send_err(Some(rid), ErrorCode::RateLimited).await;
        }
        let mut valid = match item.validate() {
            Ok(v) => v,
            Err(code) => return self.send_err(Some(rid), code).await,
        };
        if !self.confine_folder(rid, &mut valid.dest_dir).await? {
            return Ok(());
        }
        let req = StreamEnqueueRequest {
            url: valid.source.url,
            referrer_url: valid.source.referrer,
            headers: redacted_headers(valid.source.headers),
            proxy: None,
            allow_private_network: false,
            variant_id: valid.variant_id,
            audio_id: valid.audio_id,
            dest_dir: valid.dest_dir.map(|d| d.to_string_lossy().into_owned()),
            filename: valid.filename,
            source_title: valid.source_title,
            start_paused: false,
            tags: vec![self.client_tag().to_owned()],
        };
        match self.api.enqueue_stream(&req).await {
            Ok(resp) => {
                self.open_app_once();
                self.send_json(&EnqueueStreamOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    id: resp.id,
                    state: format!("{:?}", resp.state),
                    dedup: resp.dedup_warning.map(|d| DedupInfo {
                        existing_id: d.existing_id,
                        kind: d.match_kind,
                    }),
                    dropped_headers: valid.source.dropped_headers,
                })
                .await
            }
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_inspect_media(&self, rid: u32, raw_url: &str) -> Result<(), FrameError> {
        let url = match sanitize::validate_url(raw_url).map_err(ErrorCode::from_sanitize) {
            Ok(u) => u,
            Err(code) => return self.send_err(Some(rid), code).await,
        };
        let req = MediaInspectRequest {
            url,
            referrer_url: None,
            headers: BTreeMap::new(),
            allow_private_network: false,
        };
        match self.api.inspect_media(&req).await {
            Ok(resp) => self.send_json(&media_reply(rid, resp)).await,
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_enqueue_media(&self, rid: u32, item: &MediaItem) -> Result<(), FrameError> {
        let allowed = self.enqueue_limiter.lock().is_ok_and(|mut b| b.try_take());
        if !allowed {
            return self.send_err(Some(rid), ErrorCode::RateLimited).await;
        }
        let mut valid = match item.validate() {
            Ok(v) => v,
            Err(code) => return self.send_err(Some(rid), code).await,
        };
        if !self.confine_folder(rid, &mut valid.dest_dir).await? {
            return Ok(());
        }
        let req = MediaEnqueueRequest {
            url: valid.url,
            dest_dir: valid.dest_dir.map(|d| d.to_string_lossy().into_owned()),
            filename: valid.filename,
            format_selector: valid.format_selector,
            allow_playlist: valid.allow_playlist,
            embed_subtitles: valid.embed.subtitles,
            embed_chapters: valid.embed.chapters,
            embed_thumbnail: valid.embed.thumbnail,
            allow_private_network: false,
            source_title: valid.source_title,
            // The app asks where to save what has this tag. The many files of a playlist have no
            // single name and place to ask for.
            tags: if valid.allow_playlist {
                Vec::new()
            } else {
                vec![self.client_tag().to_owned()]
            },
            start_paused: false,
        };
        match self.api.enqueue_media(&req).await {
            Ok(resp) => {
                self.open_app_once();
                self.send_json(&EnqueueMediaOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                    id: resp.id,
                    state: format!("{:?}", resp.state),
                })
                .await
            }
            Err(err) => self.send_daemon_err(rid, &err).await,
        }
    }

    async fn handle_subscribe(&self, rid: u32) -> Result<(), FrameError> {
        // Ensure at most one event WebSocket task runs per host session (drop guard before `.await`).
        let already_running = self
            .event_task
            .lock()
            .is_ok_and(|guard| guard.as_ref().is_some_and(|h| !h.is_finished()));
        if already_running {
            return self
                .send_json(&EmptyOk {
                    v: NATIVE_PROTOCOL_VERSION,
                    rid,
                    ok: true,
                })
                .await;
        }
        let mut feed = match self.api.subscribe_events(1000).await {
            Ok(f) => f,
            Err(err) => return self.send_daemon_err(rid, &err).await,
        };
        self.send_json(&EmptyOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
        })
        .await?;

        let api = Arc::clone(&self.api);
        let out_tx = self.out_tx.clone();
        let task = tokio::spawn(async move {
            emit_event(
                &out_tx,
                &DaemonStateEvent {
                    v: NATIVE_PROTOCOL_VERSION,
                    event: "daemon_state",
                    state: DaemonState::Online,
                },
            )
            .await;
            let mut last_summary: Option<Instant> = None;
            loop {
                match feed.next_event().await {
                    Ok(Some(DownloadEvent::ProgressBatch(batch))) => {
                        if last_summary.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                            last_summary = Some(Instant::now());
                            emit_event(
                                &out_tx,
                                &SummaryEvent {
                                    v: NATIVE_PROTOCOL_VERSION,
                                    event: "summary",
                                    active: u32::try_from(batch.items.len()).unwrap_or(u32::MAX),
                                    global_bps: batch.global_bps,
                                },
                            )
                            .await;
                        }
                    }
                    Ok(Some(DownloadEvent::SmartRefreshRequired { .. })) => {
                        emit_attention_snapshot(&api, &out_tx).await;
                    }
                    Ok(Some(DownloadEvent::StateChanged { from, to, .. }))
                        if from == DownloadState::AwaitingRefresh
                            || to == DownloadState::AwaitingRefresh =>
                    {
                        emit_attention_snapshot(&api, &out_tx).await;
                    }
                    Ok(Some(DownloadEvent::Lagged { .. })) => {
                        if let Ok(s) = api.stats().await {
                            emit_event(
                                &out_tx,
                                &SummaryEvent {
                                    v: NATIVE_PROTOCOL_VERSION,
                                    event: "summary",
                                    active: u32::try_from(s.active).unwrap_or(u32::MAX),
                                    global_bps: s.global_bps,
                                },
                            )
                            .await;
                        }
                        emit_attention_snapshot(&api, &out_tx).await;
                    }
                    Ok(Some(_)) => {}
                    Ok(None) | Err(_) => {
                        emit_event(
                            &out_tx,
                            &DaemonStateEvent {
                                v: NATIVE_PROTOCOL_VERSION,
                                event: "daemon_state",
                                state: DaemonState::Offline,
                            },
                        )
                        .await;
                        break;
                    }
                }
            }
        });
        if let Ok(mut guard) = self.event_task.lock() {
            *guard = Some(task);
        }
        Ok(())
    }

    async fn handle_unsubscribe(&self, rid: u32) -> Result<(), FrameError> {
        self.stop_event_task().await;
        self.send_json(&EmptyOk {
            v: NATIVE_PROTOCOL_VERSION,
            rid,
            ok: true,
        })
        .await
    }

    /// Waits until the task is gone: it owns a sender of the output channel, and the writer thread
    /// ends only when all senders are gone. An aborted task that nobody polls would keep it, and
    /// so the process, for ever.
    async fn stop_event_task(&self) {
        let task = self.event_task.lock().ok().and_then(|mut g| g.take());
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }

    async fn abort_all_uncommitted(&self) {
        let ids: Vec<String> = self
            .uncommitted_handoffs
            .lock()
            .map(|mut map| map.drain().map(|(id, _)| id).collect())
            .unwrap_or_default();
        for id in ids {
            let _ = self.api.cancel(&id, true).await;
            let _ = self.api.delete_download(&id, true).await;
        }
    }
}

fn is_transient_ipc_err(err: &IpcError) -> bool {
    matches!(
        err,
        IpcError::DaemonUnavailable(_)
            | IpcError::Unauthorized(_)
            | IpcError::Protocol(_)
            | IpcError::Io(_)
            | IpcError::Platform(_)
    )
}

fn redacted_headers(headers: BTreeMap<String, String>) -> BTreeMap<String, Redacted<String>> {
    headers
        .into_iter()
        .map(|(name, value)| (name, Redacted::new(value)))
        .collect()
}

/// The daemon's answer without control characters and with bounded texts, as the extension shows it.
fn media_reply(rid: u32, found: MediaInspectResponse) -> InspectMediaOk {
    let text = |raw: String, max: usize| -> String {
        raw.chars().filter(|c| !c.is_control()).take(max).collect()
    };
    let options = found
        .variants
        .into_iter()
        .take(MAX_STREAM_CHOICES)
        .filter_map(|v| {
            let label = v.label.or(v.resolution);
            Some(InspectMediaOptionOut {
                format_selector: v.format_selector?,
                label: text(label.unwrap_or_else(|| "Best quality".to_owned()), 64),
                ext: text(v.ext.unwrap_or_else(|| "MP4".to_owned()), 16),
                estimated_bytes: v.estimated_bytes,
                audio_only: v.audio_only,
            })
        })
        .collect();
    InspectMediaOk {
        v: NATIVE_PROTOCOL_VERSION,
        rid,
        ok: true,
        title: found.title.map(|t| text(t, MAX_STREAM_TEXT_CHARS)),
        duration_ms: found.duration_ms,
        drm: found.drm_status == "drm_unsupported",
        is_live: found.is_live,
        missing_tool: found.needs_ffmpeg.then_some("ffmpeg"),
        options,
    }
}

/// Playlist text is chosen by the site, so every list and text in the reply is bounded.
fn inspection_reply(rid: u32, resp: StreamInspectResponse) -> InspectStreamOk {
    let short = |text: String| -> String {
        text.chars()
            .filter(|c| !c.is_control())
            .take(MAX_STREAM_TEXT_CHARS)
            .collect()
    };
    InspectStreamOk {
        v: NATIVE_PROTOCOL_VERSION,
        rid,
        ok: true,
        supported: resp.supported,
        reason: resp.reason.map(short),
        kind: match resp.kind {
            Some(StreamKind::Hls) => "hls",
            Some(StreamKind::Dash) => "dash",
            None => "unknown",
        },
        drm_status: if resp.drm_protected {
            DrmStatus::DrmUnsupported
        } else {
            DrmStatus::Clear
        },
        variants: resp
            .variants
            .into_iter()
            .take(MAX_STREAM_CHOICES)
            .map(|v| StreamVariantOut {
                id: v.id,
                width: v.width,
                height: v.height,
                bandwidth: v.bandwidth,
                codecs: v.codecs.map(short),
                supported: v.supported,
            })
            .collect(),
        audio: resp
            .audio
            .into_iter()
            .take(MAX_STREAM_CHOICES)
            .map(|a| StreamAudioOut {
                id: a.id,
                name: short(a.name),
                language: a.language.map(short),
                default: a.default,
            })
            .collect(),
        duration_ms: resp.duration_ms,
        estimated_bytes: resp.estimated_bytes,
    }
}

fn build_enqueue_request(
    valid: crate::protocol::ValidatedItem,
    client_tag: &str,
    start_paused: bool,
) -> EnqueueRequest {
    let headers = redacted_headers(valid.headers);
    // Build EnqueueRequest strictly from safe browser-supplied fields only.
    EnqueueRequest {
        url: valid.url,
        referrer_url: valid.referrer,
        source_title: valid.title,
        headers,
        dest_dir: None,
        filename: valid.filename,
        priority_mode: dm_protocol::v1::PriorityMode::default(),
        expected_checksum: None,
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused,
        tags: vec![client_tag.to_owned()],
        notes: None,
        allowed_hosts: None,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions::default(),
    }
}

fn is_committable(state: DownloadState, downloaded_bytes: u64) -> bool {
    matches!(
        state,
        DownloadState::Verifying | DownloadState::Finalizing | DownloadState::Completed
    ) || (state == DownloadState::Running && downloaded_bytes > 0)
}

fn unix_now_secs() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
    )
    .unwrap_or(i64::MAX)
}

async fn resolve_attention_item(
    api: &Arc<dyn DaemonApi>,
    s: dm_protocol::v1::DownloadSummary,
    now_secs: i64,
) -> AttentionItem {
    let host = Url::parse(&s.original_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let updated_secs = s.updated_at / 1000;
    let age_secs = u64::try_from(now_secs.saturating_sub(updated_secs).max(0)).unwrap_or(0);
    let referrer = match api.get_download(&s.id).await {
        Ok(detail) => detail
            .referrer_url
            .as_deref()
            .and_then(|r| sanitize::validate_url(r).ok()),
        Err(_) => None,
    };
    AttentionItem {
        id: s.id,
        filename: s.filename,
        host,
        referrer,
        age_secs,
    }
}

async fn emit_event<T: serde::Serialize>(out_tx: &mpsc::Sender<Vec<u8>>, value: &T) {
    if let Ok(bytes) = to_frame_bytes(value)
        && bytes.len() <= MAX_EVENT_FRAME_BYTES
        && bytes.len() <= MAX_OUT
    {
        let _ = out_tx.send(bytes).await;
    }
}

async fn emit_attention_snapshot(api: &Arc<dyn DaemonApi>, out_tx: &mpsc::Sender<Vec<u8>>) {
    let Ok(page) = api
        .list_attention(u32::try_from(MAX_ATTENTION_EVENT_ITEMS).unwrap_or(5), None)
        .await
    else {
        return;
    };
    let now = unix_now_secs();
    let mut items: Vec<AttentionItem> = Vec::with_capacity(MAX_ATTENTION_EVENT_ITEMS);
    for s in page.items.into_iter().take(MAX_ATTENTION_EVENT_ITEMS) {
        items.push(resolve_attention_item(api, s, now).await);
    }
    let count = u32::try_from(items.len()).unwrap_or(u32::MAX);
    emit_event(
        out_tx,
        &AttentionEvent {
            v: NATIVE_PROTOCOL_VERSION,
            event: "attention",
            count,
            items,
        },
    )
    .await;
}

/// Runs the full Native Messaging session over any async reader and bounded outbound channel.
pub async fn run_session<R: AsyncRead + Unpin>(
    reader: &mut R,
    out_tx: mpsc::Sender<Vec<u8>>,
    api: Arc<dyn DaemonApi>,
    stall: Duration,
) -> SessionEnd {
    let state = Arc::new(SessionState {
        api,
        out_tx,
        client_kind: Mutex::new(ClientKind::Chrome),
        uncommitted_handoffs: Mutex::new(HashMap::new()),
        enqueue_limiter: Mutex::new(TokenBucket::new(ENQUEUE_RATE_PER_SEC, ENQUEUE_BURST)),
        event_task: Mutex::new(None),
        app_opened: AtomicBool::new(false),
    });
    let sem = Arc::new(Semaphore::new(MAX_IN_FLIGHT));
    let mut in_flight: Vec<JoinHandle<()>> = Vec::new();

    let end = loop {
        in_flight.retain(|h| !h.is_finished());
        let bytes = match frame::read_frame_with(reader, MAX_IN, stall).await {
            Ok(None) => break SessionEnd::Eof,
            Ok(Some(b)) => b,
            Err(err) => {
                let _ = state.send_err(None, ErrorCode::from_frame(&err)).await;
                break SessionEnd::Fatal(err);
            }
        };
        let req = match parse_request(&bytes) {
            Ok(r) => r,
            Err(err) => {
                if let Err(io_err) = state.send_err(err.rid, err.code).await {
                    break SessionEnd::Fatal(io_err);
                }
                continue;
            }
        };
        let Ok(permit) = Arc::clone(&sem).acquire_owned().await else {
            break SessionEnd::Eof;
        };
        let st = Arc::clone(&state);
        in_flight.push(tokio::spawn(async move {
            let _permit = permit;
            let _ = st.handle_request(req).await;
        }));
    };

    for h in in_flight {
        let _ = h.await;
    }
    // Last, because a `subscribe` that was still in flight starts the task.
    state.stop_event_task().await;
    state.abort_all_uncommitted().await;
    end
}

/// Async adapter reading byte chunks pushed by a dedicated OS stdin reader thread so
/// `Runtime::shutdown_background()` can exit immediately without hanging on an open pipe.
struct ChannelReader {
    rx: mpsc::Receiver<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl ChannelReader {
    fn new(rx: mpsc::Receiver<io::Result<Vec<u8>>>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            eof: false,
        }
    }
}

impl AsyncRead for ChannelReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        dst: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.eof {
            return Poll::Ready(Ok(()));
        }
        if self.pos < self.buf.len() {
            let avail = &self.buf[self.pos..];
            let take = avail.len().min(dst.remaining());
            dst.put_slice(&avail[..take]);
            self.pos += take;
            if self.pos >= self.buf.len() {
                self.buf.clear();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(Ok(chunk))) => {
                if chunk.is_empty() {
                    self.eof = true;
                    return Poll::Ready(Ok(()));
                }
                let take = chunk.len().min(dst.remaining());
                dst.put_slice(&chunk[..take]);
                if take < chunk.len() {
                    self.buf = chunk;
                    self.pos = take;
                }
                Poll::Ready(Ok(()))
            }
            Poll::Ready(Some(Err(err))) => Poll::Ready(Err(err)),
            Poll::Ready(None) => {
                self.eof = true;
                Poll::Ready(Ok(()))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Spawns dedicated OS stdin reader & stdout writer threads and runs the session to completion.
/// Returning the writer `JoinHandle` lets `main()` flush stdout cleanly before
/// `runtime.shutdown_background()`.
pub async fn run_stdio(
    api: Arc<dyn DaemonApi>,
    stall: Duration,
) -> (SessionEnd, std::thread::JoinHandle<()>) {
    let (in_tx, in_rx) = mpsc::channel::<io::Result<Vec<u8>>>(32);
    let _reader_thread = std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut lock = stdin.lock();
        let mut buf = vec![0u8; 65_536];
        loop {
            match lock.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if in_tx.blocking_send(Ok(buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = in_tx.blocking_send(Err(err));
                    break;
                }
            }
        }
    });

    let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(64);
    let writer_thread = std::thread::spawn(move || {
        let stdout = io::stdout();
        let mut lock = stdout.lock();
        while let Some(payload) = out_rx.blocking_recv() {
            if payload.len() > MAX_OUT {
                continue;
            }
            let Ok(len) = u32::try_from(payload.len()) else {
                continue;
            };
            let mut buf = Vec::with_capacity(4 + payload.len());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&payload);
            if lock.write_all(&buf).is_err() || lock.flush().is_err() {
                break;
            }
        }
    });

    let mut reader = ChannelReader::new(in_rx);
    let end = run_session(&mut reader, out_tx, api, stall).await;
    (end, writer_thread)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use dm_protocol::ErrorCode as DaemonErrCode;
    use dm_protocol::v1::{
        DedupWarning, DownloadSummary, FilePresence, MediaVariantDto, PriorityMode,
    };
    use serde_json::json;
    use tokio::io::AsyncWriteExt as _;

    use super::*;

    type FeedQueue = Arc<Mutex<VecDeque<Result<Option<DownloadEvent>, IpcError>>>>;

    struct MockFeed {
        items: FeedQueue,
    }

    impl EventFeed for MockFeed {
        fn next_event(&mut self) -> BoxFut<'_, Result<Option<DownloadEvent>, IpcError>> {
            let items = Arc::clone(&self.items);
            Box::pin(async move {
                let next = items.lock().unwrap().pop_front();
                if let Some(v) = next {
                    v
                } else {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    Ok(None)
                }
            })
        }
    }

    struct MockDaemon {
        offline: AtomicBool,
        active: AtomicU32,
        max_concurrent: AtomicU32,
        next_state: Mutex<DownloadState>,
        next_downloaded: Mutex<u64>,
        /// A `Queued` download becomes `Probing` at this look at it (`0`: never).
        starts_at_look: AtomicU32,
        looks: AtomicU32,
        enqueue_calls: AtomicU32,
        app_opened: AtomicU32,
        cancelled: Mutex<Vec<(String, bool)>>,
        deleted: Mutex<Vec<(String, bool)>>,
        downloads: Mutex<BTreeMap<String, DownloadDetail>>,
        attention_rows: Mutex<Vec<DownloadSummary>>,
        refresh_result: Mutex<Option<Result<RefreshResponse, IpcError>>>,
        feed_events: FeedQueue,
        next_seq: AtomicU32,
        inspected: Mutex<Vec<StreamInspectRequest>>,
        inspection: Mutex<StreamInspectResponse>,
        streams: Mutex<Vec<StreamEnqueueRequest>>,
        media: Mutex<Vec<MediaEnqueueRequest>>,
        /// The user's download folder; it exists, as confinement requires.
        root: tempfile::TempDir,
    }

    impl MockDaemon {
        fn new() -> Self {
            Self {
                offline: AtomicBool::new(false),
                active: AtomicU32::new(0),
                max_concurrent: AtomicU32::new(4),
                next_state: Mutex::new(DownloadState::Running),
                next_downloaded: Mutex::new(1024),
                starts_at_look: AtomicU32::new(0),
                looks: AtomicU32::new(0),
                enqueue_calls: AtomicU32::new(0),
                app_opened: AtomicU32::new(0),
                cancelled: Mutex::new(Vec::new()),
                deleted: Mutex::new(Vec::new()),
                downloads: Mutex::new(BTreeMap::new()),
                attention_rows: Mutex::new(Vec::new()),
                refresh_result: Mutex::new(None),
                feed_events: Arc::new(Mutex::new(VecDeque::new())),
                next_seq: AtomicU32::new(1),
                inspected: Mutex::new(Vec::new()),
                inspection: Mutex::new(StreamInspectResponse::default()),
                streams: Mutex::new(Vec::new()),
                media: Mutex::new(Vec::new()),
                root: tempfile::TempDir::new().unwrap(),
            }
        }

        fn make_id(&self) -> String {
            let n = self.next_seq.fetch_add(1, Ordering::SeqCst);
            format!("0190a3f2-7b1c-7d2e-9a4b-{n:012x}")
        }
    }

    fn make_detail(
        id: &str,
        state: DownloadState,
        downloaded: u64,
        referrer: Option<&str>,
    ) -> DownloadDetail {
        DownloadDetail {
            summary: DownloadSummary {
                id: id.to_owned(),
                state,
                original_url: "https://cdn.example.com/file.bin".to_owned(),
                filename: "file.bin".to_owned(),
                dest_dir: "C:/dl".to_owned(),
                final_path: None,
                total_bytes: Some(10_000),
                downloaded_bytes: downloaded,
                category: "General".to_owned(),
                priority_mode: PriorityMode::default(),
                file_presence: FilePresence::Present,
                computed_blake3: None,
                error_code: None,
                error_message: None,
                created_at: 1_000,
                updated_at: 1_000,
                completed_at: None,
                pause_reason: None,
                line_place: None,
                max_bps: None,
                queue: None,
                extract: None,
                torrent: None,
            },
            final_url: None,
            referrer_url: referrer.map(str::to_owned),
            source_title: None,
            accept_ranges: true,
            etag: None,
            last_modified: None,
            content_type: None,
            expected_checksum: None,
            computed_sha256: None,
            tags: Vec::new(),
            notes: String::new(),
            error_message: None,
            protocol: None,
            motw_mechanism: None,
            handoff: None,
            postproc_status: None,
            postproc_message: None,
            signature: None,
            request_header_names: Vec::new(),
            segments: Vec::new(),
        }
    }

    impl DaemonApi for MockDaemon {
        fn health(&self) -> BoxFut<'_, Result<HealthResponse, IpcError>> {
            let offline = self.offline.load(Ordering::SeqCst);
            let active = self.active.load(Ordering::SeqCst);
            Box::pin(async move {
                if offline {
                    return Err(IpcError::DaemonUnavailable("down".to_owned()));
                }
                Ok(HealthResponse {
                    api_version: 1,
                    daemon_version: "0.1.0".to_owned(),
                    pid: 4242,
                    portable: true,
                    uptime_ms: 10_000,
                    active_downloads: active,
                    insecure: false,
                    supports_allowed_hosts: true,
                    replaced: false,
                    can_restart: Some(true),
                })
            })
        }

        fn stats(&self) -> BoxFut<'_, Result<DownloadStatsResponse, IpcError>> {
            let offline = self.offline.load(Ordering::SeqCst);
            let active = u64::from(self.active.load(Ordering::SeqCst));
            let attn = self.attention_rows.lock().unwrap().len() as u64;
            Box::pin(async move {
                if offline {
                    return Err(IpcError::DaemonUnavailable("down".to_owned()));
                }
                let mut counts_by_state = BTreeMap::new();
                counts_by_state.insert("AwaitingRefresh".to_owned(), attn);
                Ok(DownloadStatsResponse {
                    counts_by_state,
                    counts_by_category: BTreeMap::new(),
                    global_bps: 123_456,
                    active,
                    queued: 0,
                    effective_max_bps: None,
                    throttle_reason: None,
                    metered_status: dm_protocol::v1::MeteredStatus::Unknown,
                })
            })
        }

        fn get_settings(&self) -> BoxFut<'_, Result<SettingsView, IpcError>> {
            let max_c = u8::try_from(self.max_concurrent.load(Ordering::SeqCst)).unwrap_or(4);
            Box::pin(async move {
                Ok(SettingsView {
                    default_dest_dir: self.root.path().to_string_lossy().into_owned(),
                    max_concurrent_downloads: max_c,
                    default_max_conns_per_download: 8,
                    write_buffer_mb: 16,
                    global_max_bps: None,
                    http3_mode: dm_protocol::v1::Http3Mode::default(),
                    overwrite_existing: false,
                    sqlite_synchronous_full: false,
                    pause_on_metered: false,
                    keep_awake: true,
                    overflow_dir: None,
                    queues: Vec::new(),
                    watch_dir: None,
                })
            })
        }

        fn enqueue(&self, req: &EnqueueRequest) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
            let offline = self.offline.load(Ordering::SeqCst);
            let state = *self.next_state.lock().unwrap();
            let dl = *self.next_downloaded.lock().unwrap();
            let id = self.make_id();
            let dedup = req.url.contains("dup.bin").then(|| DedupWarning {
                existing_id: "0190a3f2-7b1c-7d2e-9a4b-000000000099".to_owned(),
                final_path: None,
                match_kind: "url".to_owned(),
            });
            let url = req.url.clone();
            Box::pin(async move {
                if offline {
                    return Err(IpcError::DaemonUnavailable("down".to_owned()));
                }
                self.enqueue_calls.fetch_add(1, Ordering::SeqCst);
                let mut detail = make_detail(&id, state, dl, None);
                detail.summary.original_url = url;
                self.downloads.lock().unwrap().insert(id.clone(), detail);
                Ok(EnqueueResponse {
                    id,
                    state,
                    dedup_warning: dedup,
                })
            })
        }

        fn get_download(&self, id: &str) -> BoxFut<'_, Result<DownloadDetail, IpcError>> {
            let look = self.looks.fetch_add(1, Ordering::SeqCst) + 1;
            let mut downloads = self.downloads.lock().unwrap();
            if look == self.starts_at_look.load(Ordering::SeqCst)
                && let Some(d) = downloads.get_mut(id)
            {
                d.summary.state = DownloadState::Probing;
            }
            let detail = downloads.get(id).cloned();
            drop(downloads);
            Box::pin(async move {
                detail.ok_or_else(|| IpcError::Api {
                    status: 404,
                    code: DaemonErrCode::NotFound,
                    message: "not found".to_owned(),
                    retryable: false,
                })
            })
        }

        fn list_attention(
            &self,
            limit: u32,
            cursor: Option<&str>,
        ) -> BoxFut<'_, Result<ListDownloadsResponse, IpcError>> {
            let rows = self.attention_rows.lock().unwrap().clone();
            let start = cursor
                .and_then(|c| rows.iter().position(|r| r.id == c))
                .unwrap_or(0);
            let take = limit as usize;
            let page: Vec<_> = rows.iter().skip(start).take(take).cloned().collect();
            let next_cursor = rows.get(start + take).map(|r| r.id.clone());
            Box::pin(async move {
                Ok(ListDownloadsResponse {
                    items: page,
                    next_cursor,
                })
            })
        }

        fn cancel(&self, id: &str, delete_partial: bool) -> BoxFut<'_, Result<(), IpcError>> {
            self.cancelled
                .lock()
                .unwrap()
                .push((id.to_owned(), delete_partial));
            Box::pin(async { Ok(()) })
        }

        fn delete_download(&self, id: &str, delete_file: bool) -> BoxFut<'_, Result<(), IpcError>> {
            self.deleted
                .lock()
                .unwrap()
                .push((id.to_owned(), delete_file));
            self.downloads.lock().unwrap().remove(id);
            Box::pin(async { Ok(()) })
        }

        fn refresh(
            &self,
            _id: &str,
            _req: &RefreshRequest,
        ) -> BoxFut<'_, Result<RefreshResponse, IpcError>> {
            let res = self
                .refresh_result
                .lock()
                .unwrap()
                .take()
                .unwrap_or(Ok(RefreshResponse {
                    id: "x".to_owned(),
                    state: DownloadState::Queued,
                    verified_by: RefreshVerificationMethod::Etag,
                }));
            Box::pin(async move { res })
        }

        fn inspect_stream(
            &self,
            req: &StreamInspectRequest,
        ) -> BoxFut<'_, Result<StreamInspectResponse, IpcError>> {
            self.inspected.lock().unwrap().push(req.clone());
            let reply = self.inspection.lock().unwrap().clone();
            Box::pin(async move { Ok(reply) })
        }

        fn enqueue_stream(
            &self,
            req: &StreamEnqueueRequest,
        ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
            self.streams.lock().unwrap().push(req.clone());
            let id = self.make_id();
            Box::pin(async move {
                Ok(EnqueueResponse {
                    id,
                    state: DownloadState::Queued,
                    dedup_warning: None,
                })
            })
        }

        fn enqueue_media(
            &self,
            req: &MediaEnqueueRequest,
        ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
            self.media.lock().unwrap().push(req.clone());
            let id = self.make_id();
            Box::pin(async move {
                Ok(EnqueueResponse {
                    id,
                    state: DownloadState::Running,
                    dedup_warning: None,
                })
            })
        }

        fn inspect_media(
            &self,
            _req: &MediaInspectRequest,
        ) -> BoxFut<'_, Result<MediaInspectResponse, IpcError>> {
            Box::pin(async move { Ok(MediaInspectResponse::default()) })
        }

        fn pause_all(&self) -> BoxFut<'_, Result<u32, IpcError>> {
            Box::pin(async { Ok(2) })
        }

        fn resume_all(&self, _restart_from_zero: bool) -> BoxFut<'_, Result<u32, IpcError>> {
            Box::pin(async { Ok(2) })
        }

        fn subscribe_events(
            &self,
            _interval_ms: u64,
        ) -> BoxFut<'_, Result<Box<dyn EventFeed>, IpcError>> {
            let items = Arc::clone(&self.feed_events);
            Box::pin(async move { Ok(Box::new(MockFeed { items }) as Box<dyn EventFeed>) })
        }

        fn start_daemon(&self) -> BoxFut<'_, Result<DaemonState, ErrorCode>> {
            self.offline.store(false, Ordering::SeqCst);
            Box::pin(async { Ok(DaemonState::Online) })
        }

        fn open_app(&self) {
            self.app_opened.fetch_add(1, Ordering::SeqCst);
        }
    }

    async fn run_frames(
        api: Arc<MockDaemon>,
        frames: &[&str],
    ) -> (SessionEnd, Vec<serde_json::Value>) {
        let (mut tx, mut rx) = tokio::io::duplex(256 * 1024);
        for f in frames {
            let len = u32::try_from(f.len()).unwrap();
            tx.write_all(&len.to_le_bytes()).await.unwrap();
            tx.write_all(f.as_bytes()).await.unwrap();
        }
        tx.shutdown().await.unwrap();
        let (out_tx, mut out_rx) = mpsc::channel(256);
        let end = run_session(&mut rx, out_tx, api, Duration::from_secs(5)).await;
        let mut out = Vec::new();
        while let Some(b) = out_rx.recv().await {
            out.push(serde_json::from_slice(&b).unwrap());
        }
        (end, out)
    }

    #[tokio::test]
    async fn queue_full_prevents_enqueue_and_queued_is_not_committable() {
        let api = Arc::new(MockDaemon::new());
        api.active.store(4, Ordering::SeqCst);
        api.max_concurrent.store(4, Ordering::SeqCst);
        let (_, out) = run_frames(
            Arc::clone(&api),
            &[r#"{"v":1,"rid":1,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/a.bin","consent":{"cookies":false,"authorization":false}}]}"#],
        )
        .await;
        assert_eq!(out[0]["error"]["code"], "queue_full");
        assert_eq!(api.enqueue_calls.load(Ordering::SeqCst), 0);

        // Queued job => committable: false.
        let api2 = Arc::new(MockDaemon::new());
        *api2.next_state.lock().unwrap() = DownloadState::Queued;
        *api2.next_downloaded.lock().unwrap() = 0;
        let (_, out2) = run_frames(
            Arc::clone(&api2),
            &[r#"{"v":1,"rid":2,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/b.bin","consent":{"cookies":false,"authorization":false}}]}"#],
        )
        .await;
        assert_eq!(out2[0]["accepted"][0]["committable"], false);
        // Because EOF arrived before commit, uncommitted intercept job is auto-aborted.
        assert_eq!(api2.cancelled.lock().unwrap().len(), 1);
        assert_eq!(api2.deleted.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn inspect_stream_uses_the_native_engine_and_bounds_the_reply() {
        let api = Arc::new(MockDaemon::new());
        *api.inspection.lock().unwrap() = StreamInspectResponse {
            supported: true,
            kind: Some(StreamKind::Hls),
            variants: (0..100)
                .map(|id| dm_protocol::v1::StreamVariantDto {
                    id,
                    width: Some(1280),
                    height: Some(720),
                    bandwidth: Some(2_500_000),
                    codecs: Some("avc1".to_owned()),
                    supported: true,
                })
                .collect(),
            audio: vec![dm_protocol::v1::StreamAudioDto {
                id: 7,
                name: format!("a\u{7}{}", "x".repeat(1000)),
                language: Some("en".to_owned()),
                default: true,
            }],
            duration_ms: Some(60_000),
            ..StreamInspectResponse::default()
        };
        let frame = r#"{"v":1,"rid":1,"op":"inspect_stream","url":"https://cdn.example.com/a.m3u8","referrer":"https://example.com/","headers":{"Cookie":"a=1","Authorization":"Bearer t"},"consent":{"cookies":true,"authorization":false}}"#;
        let (_, out) = run_frames(Arc::clone(&api), &[frame]).await;
        assert_eq!(out[0]["ok"], true, "{}", out[0]);
        assert_eq!(out[0]["supported"], true);
        assert_eq!(out[0]["kind"], "hls");
        assert_eq!(out[0]["drm_status"], "clear");
        assert_eq!(
            out[0]["variants"].as_array().unwrap().len(),
            MAX_STREAM_CHOICES
        );
        let name = out[0]["audio"][0]["name"].as_str().unwrap();
        assert_eq!(name.chars().count(), MAX_STREAM_TEXT_CHARS);
        assert!(!name.chars().any(char::is_control));

        let seen = api.inspected.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(!seen[0].allow_private_network);
        assert!(seen[0].proxy.is_none());
        assert_eq!(seen[0].headers.keys().collect::<Vec<_>>(), ["Cookie"]);

        // Protected: extensions of before this change stop on `drm_unsupported`.
        *api.inspection.lock().unwrap() = StreamInspectResponse {
            reason: Some("protected".to_owned()),
            drm_protected: true,
            ..StreamInspectResponse::default()
        };
        let (_, out) = run_frames(Arc::clone(&api), &[frame]).await;
        assert_eq!(out[0]["supported"], false);
        assert_eq!(out[0]["drm_status"], "drm_unsupported");
    }

    #[tokio::test]
    async fn enqueue_media_forwards_valid_urls_and_rejects_bad_schemes() {
        let api = Arc::new(MockDaemon::new());
        let good = r#"{"v":1,"rid":1,"op":"enqueue_media","url":"https://www.youtube.com/watch?v=dQw4w9WgXcQ","filename":"$HOME 100%(title)s.mp4","source_title":"A title"}"#;
        let bad = r#"{"v":1,"rid":2,"op":"enqueue_media","url":"file:///etc/passwd"}"#;
        let title = r#"{"v":1,"rid":3,"op":"enqueue_media","url":"https://example.com/","source_title":"a\nb"}"#;
        let list = r#"{"v":1,"rid":4,"op":"enqueue_media","url":"https://example.com/","allow_playlist":true}"#;
        let (_, out) = run_frames(Arc::clone(&api), &[good, bad, title, list]).await;
        assert_eq!(out[0]["ok"], true, "{}", out[0]);
        assert_eq!(out[0]["state"], "Running");
        assert_eq!(out[1]["ok"], false, "{}", out[1]);
        assert_eq!(out[2]["ok"], false, "{}", out[2]);
        let sent = api.media.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0].source_title.as_deref(), Some("A title"));
        // The app asks where to save one video, but not for each of a playlist.
        assert_eq!(sent[0].tags, ["browser:chrome"]);
        assert!(sent[1].allow_playlist && sent[1].tags.is_empty());
        assert_eq!(sent[0].url, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(!sent[0].allow_playlist);
        // Neither a private address nor a name that is a template.
        assert!(!sent[0].allow_private_network);
        assert_eq!(sent[0].filename.as_deref(), Some("_HOME 100_(title)s.mp4"));
    }

    #[test]
    fn a_media_reply_holds_only_choices_with_a_selector_and_clean_texts() {
        let variant = |label: Option<&str>, selector: Option<&str>| MediaVariantDto {
            label: label.map(str::to_owned),
            resolution: Some("1920x1080".to_owned()),
            format_selector: selector.map(str::to_owned),
            estimated_bytes: Some(7),
            ..MediaVariantDto::default()
        };
        let mut found = MediaInspectResponse {
            drm_status: "clear".to_owned(),
            title: Some("A\u{7}\ntitle".to_owned()),
            duration_ms: Some(5),
            variants: vec![
                variant(Some("1080p\u{0}"), Some("b")),
                variant(None, Some("bv")),
                variant(Some("a stream"), None),
            ],
            ..MediaInspectResponse::default()
        };
        let reply = serde_json::to_value(media_reply(4, found.clone())).unwrap();
        assert_eq!(
            reply,
            json!({
                "v": NATIVE_PROTOCOL_VERSION, "rid": 4, "ok": true,
                "title": "Atitle", "duration_ms": 5, "drm": false, "is_live": false,
                "options": [
                    {"label": "1080p", "ext": "MP4", "format_selector": "b", "estimated_bytes": 7, "audio_only": false},
                    {"label": "1920x1080", "ext": "MP4", "format_selector": "bv", "estimated_bytes": 7, "audio_only": false},
                ],
            })
        );
        found.drm_status = "drm_unsupported".to_owned();
        found.needs_ffmpeg = true;
        found.variants = vec![variant(Some("x"), Some("b")); MAX_STREAM_CHOICES + 1];
        let reply = serde_json::to_value(media_reply(4, found)).unwrap();
        assert_eq!(reply["drm"], true);
        assert_eq!(reply["missing_tool"], "ffmpeg");
        assert_eq!(
            reply["options"].as_array().unwrap().len(),
            MAX_STREAM_CHOICES
        );
    }

    #[tokio::test]
    async fn enqueue_stream_forwards_the_choice_and_keeps_to_the_download_folder() {
        let api = Arc::new(MockDaemon::new());
        // Forward slashes need no escaping in JSON and are valid on Windows too.
        let root = api.root.path().to_string_lossy().replace('\\', "/");
        let root = root.as_str();
        let frame = |rid: u32, folder: &str| {
            format!(
                r#"{{"v":1,"rid":{rid},"op":"enqueue_stream","url":"https://cdn.example.com/a.m3u8","consent":{{"cookies":false,"authorization":false}},"headers":{{"Cookie":"a=1"}},"variant_id":3,"audio_id":1,"filename":"clip.mp4","source_title":"A page"{folder}}}"#
            )
        };
        let good = [
            frame(1, ""),
            frame(2, &format!(r#","dest_dir":"{root}/clips""#)),
        ];
        let good: Vec<&str> = good.iter().map(String::as_str).collect();
        let (_, out) = run_frames(Arc::clone(&api), &good).await;
        assert_eq!(out.len(), 2);
        for reply in &out {
            assert_eq!(reply["ok"], true, "{reply}");
            assert_eq!(reply["state"], "Queued");
            assert_eq!(reply["dropped_headers"], 1);
        }
        let sent = api.streams.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        for req in &sent {
            assert_eq!((req.variant_id, req.audio_id), (Some(3), Some(1)));
            assert_eq!(req.filename.as_deref(), Some("clip.mp4"));
            assert_eq!(req.source_title.as_deref(), Some("A page"));
            assert!(req.headers.is_empty() && req.proxy.is_none());
            assert!(!req.allow_private_network && !req.start_paused);
        }
        let chosen: Vec<_> = sent.iter().filter_map(|r| r.dest_dir.as_deref()).collect();
        let clips = api.root.path().join("clips");
        assert_eq!(chosen.iter().map(Path::new).collect::<Vec<_>>(), [&clips]);
        assert_eq!(
            api.enqueue_calls.load(Ordering::SeqCst),
            0,
            "a stream never becomes a plain download"
        );

        let elsewhere = [
            format!("{root}-other"),
            format!("{root}/../etc"),
            format!("{root}/clips:stream"),
            format!("{root}/./clips"),
            "clips".to_owned(),
            String::new(),
            if cfg!(windows) { "C:/" } else { "/" }.to_owned(),
        ];
        for folder in elsewhere {
            let bad = frame(3, &format!(r#","dest_dir":"{folder}""#));
            let (_, out) = run_frames(Arc::clone(&api), &[&bad]).await;
            assert_eq!(out[0]["error"]["code"], "invalid_request", "{folder}");
        }
        assert_eq!(api.streams.lock().unwrap().len(), 2);
    }

    /// `main` waits for the writer thread, which ends when the last sender is gone. The runtime is
    /// left first, as in `main`, so nothing cleans up afterwards.
    #[test]
    fn session_with_events_leaves_no_sender_behind() {
        let sub = br#"{"v":1,"rid":1,"op":"subscribe"}"#;
        let mut input = u32::try_from(sub.len()).unwrap().to_le_bytes().to_vec();
        input.extend_from_slice(sub);
        let (out_tx, mut out_rx) = mpsc::channel(64);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let api = Arc::new(MockDaemon::new());
        let mut reader = input.as_slice();
        let end = runtime.block_on(run_session(
            &mut reader,
            out_tx,
            api,
            Duration::from_secs(5),
        ));
        assert_eq!(end, SessionEnd::Eof);
        while out_rx.try_recv().is_ok() {}
        assert_eq!(
            out_rx.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        );
    }

    #[tokio::test]
    async fn intercept_reports_queued_only_when_the_scheduler_does_not_start_the_download() {
        let enqueue = |rid: u32, source: &str| {
            format!(
                r#"{{"v":1,"rid":{rid},"op":"enqueue","source":"{source}","items":[{{"url":"https://cdn.example.com/a.mp4","consent":{{"cookies":false,"authorization":false}}}}]}}"#
            )
        };
        // The daemon stores every download as `Queued`; here the scheduler starts it a moment later.
        let api = Arc::new(MockDaemon::new());
        *api.next_state.lock().unwrap() = DownloadState::Queued;
        api.starts_at_look.store(3, Ordering::SeqCst);
        let (_, out) = run_frames(Arc::clone(&api), &[&enqueue(1, "intercept")]).await;
        assert_eq!(out[0]["accepted"][0]["state"], "Probing", "{}", out[0]);
        assert_eq!(out[0]["accepted"][0]["committable"], false);

        // No free place: it stays `Queued`, and the answer comes well inside the 1.5 s of the extension.
        let api = Arc::new(MockDaemon::new());
        *api.next_state.lock().unwrap() = DownloadState::Queued;
        let start = std::time::Instant::now();
        let (_, out) = run_frames(Arc::clone(&api), &[&enqueue(1, "intercept")]).await;
        assert_eq!(out[0]["accepted"][0]["state"], "Queued", "{}", out[0]);
        assert_eq!(out[0]["accepted"][0]["committable"], false);
        assert!(start.elapsed() >= FIRST_STATE_LIMIT);
        assert!(start.elapsed() < Duration::from_millis(1_400));

        // Nobody waits for the state of a download that the browser does not hold.
        let api = Arc::new(MockDaemon::new());
        *api.next_state.lock().unwrap() = DownloadState::Queued;
        let (_, out) = run_frames(Arc::clone(&api), &[&enqueue(1, "context_menu")]).await;
        assert_eq!(out[0]["accepted"][0]["state"], "Queued", "{}", out[0]);
        assert_eq!(api.looks.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn the_app_is_started_once_and_only_for_a_download() {
        let api = Arc::new(MockDaemon::new());
        let (_, _) = run_frames(Arc::clone(&api), &[r#"{"v":1,"rid":1,"op":"status"}"#]).await;
        assert_eq!(api.app_opened.load(Ordering::SeqCst), 0);
        let enqueue = r#"{"v":1,"rid":1,"op":"enqueue","source":"context_menu","items":[{"url":"https://cdn.example.com/a.mp4","consent":{"cookies":false,"authorization":false}}]}"#;
        let (_, _) = run_frames(Arc::clone(&api), &[enqueue, enqueue]).await;
        assert_eq!(api.enqueue_calls.load(Ordering::SeqCst), 2);
        assert_eq!(api.app_opened.load(Ordering::SeqCst), 1);
    }

    #[cfg(windows)]
    #[test]
    fn the_app_gets_a_plain_path() {
        let app = |daemon: &str| app_beside(Path::new(daemon));
        assert_eq!(
            app(r"\\?\C:\Downdeck\downdeck-daemon.exe"),
            Path::new(r"C:\Downdeck\downdeck-desktop.exe")
        );
        let share = r"\\?\UNC\server\share\downdeck-desktop.exe";
        assert_eq!(app(share), Path::new(share));
    }

    /// The mock's file has 10,000 bytes.
    #[tokio::test]
    async fn only_the_file_that_the_browser_reported_is_taken_over() {
        async fn send(tx: &mut tokio::io::DuplexStream, s: String) {
            let mut b = u32::try_from(s.len()).unwrap().to_le_bytes().to_vec();
            b.extend_from_slice(s.as_bytes());
            tx.write_all(&b).await.unwrap();
        }
        for (reported, matches, committed) in [
            (r#","size_hint":10000"#, "yes", true),
            (r#","size_hint":9999"#, "no", false),
            ("", "unknown", true),
        ] {
            let api = Arc::new(MockDaemon::new());
            let enqueue = format!(
                r#"{{"v":1,"rid":1,"op":"enqueue","source":"intercept","items":[{{"url":"https://cdn.example.com/a.mp4"{reported},"consent":{{"cookies":false,"authorization":false}}}}]}}"#
            );
            let id = "0190a3f2-7b1c-7d2e-9a4b-000000000001";
            let confirm = format!(r#"{{"v":1,"rid":2,"op":"confirm","id":"{id}","commit":true}}"#);
            let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
            let (out_tx, mut out_rx) = mpsc::channel(64);
            tokio::spawn(
                async move { run_session(&mut rx, out_tx, api, Duration::from_secs(5)).await },
            );
            send(&mut tx, enqueue).await;
            let _ = out_rx.recv().await.unwrap();
            send(&mut tx, confirm).await;
            let reply: serde_json::Value =
                serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
            assert_eq!(reply["matches"], matches, "{reply}");
            assert_eq!(reply["committed"], committed, "{reply}");
        }

        let zip = ExpectedFile {
            size: None,
            mime: Some("application/zip".to_owned()),
        };
        assert_eq!(
            zip.compare(None, Some("text/html; charset=utf-8")),
            Match::No
        );
        assert_eq!(
            zip.compare(None, Some("application/octet-stream")),
            Match::Unknown
        );
    }

    #[tokio::test]
    async fn abort_handoff_rules_and_non_intercept_survival() {
        async fn send(tx: &mut tokio::io::DuplexStream, s: String) {
            let mut b = u32::try_from(s.len()).unwrap().to_le_bytes().to_vec();
            b.extend_from_slice(s.as_bytes());
            tx.write_all(&b).await.unwrap();
        }
        let api = Arc::new(MockDaemon::new());
        let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
        let (out_tx, mut out_rx) = mpsc::channel(64);
        let api_c = Arc::clone(&api);
        let task = tokio::spawn(async move {
            run_session(&mut rx, out_tx, api_c, Duration::from_secs(5)).await
        });

        // 1. Intercept -> confirm{commit:true} -> abort_handoff must fail with not_abortable.
        send(&mut tx, r#"{"v":1,"rid":1,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/1.bin","consent":{"cookies":false,"authorization":false}}]}"#.to_owned()).await;
        let r1: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        let id1 = r1["accepted"][0]["id"].as_str().unwrap().to_owned();
        send(
            &mut tx,
            format!(r#"{{"v":1,"rid":2,"op":"confirm","id":"{id1}","commit":true}}"#),
        )
        .await;
        let r2: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r2["committed"], true);
        send(
            &mut tx,
            format!(r#"{{"v":1,"rid":3,"op":"abort_handoff","id":"{id1}"}}"#),
        )
        .await;
        let r3: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r3["error"]["code"], "not_abortable");

        // 2. ContextMenu job -> abort_handoff must fail with not_abortable & survive EOF.
        send(&mut tx, r#"{"v":1,"rid":4,"op":"enqueue","source":"context_menu","items":[{"url":"https://cdn.example.com/2.bin","consent":{"cookies":false,"authorization":false}}]}"#.to_owned()).await;
        let r4: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        let id2 = r4["accepted"][0]["id"].as_str().unwrap().to_owned();
        send(
            &mut tx,
            format!(r#"{{"v":1,"rid":5,"op":"abort_handoff","id":"{id2}"}}"#),
        )
        .await;
        let r5: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r5["error"]["code"], "not_abortable");

        // 3. Uncommitted intercept job -> abort_handoff cancels & deletes partial + row.
        send(&mut tx, r#"{"v":1,"rid":6,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/3.bin","consent":{"cookies":false,"authorization":false}}]}"#.to_owned()).await;
        let r6: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        let id3 = r6["accepted"][0]["id"].as_str().unwrap().to_owned();
        send(
            &mut tx,
            format!(r#"{{"v":1,"rid":7,"op":"abort_handoff","id":"{id3}"}}"#),
        )
        .await;
        let r7: serde_json::Value = serde_json::from_slice(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r7["aborted"], true);

        tx.shutdown().await.unwrap();
        assert_eq!(task.await.unwrap(), SessionEnd::Eof);
        assert_eq!(*api.cancelled.lock().unwrap(), vec![(id3.clone(), true)]);
        assert_eq!(*api.deleted.lock().unwrap(), vec![(id3, true)]);
    }

    #[tokio::test]
    async fn list_attention_5000_rows_pages_under_max_out_and_validates_referrer() {
        let api = Arc::new(MockDaemon::new());
        {
            let mut rows = api.attention_rows.lock().unwrap();
            let mut dls = api.downloads.lock().unwrap();
            for i in 0..5000u32 {
                let id = format!("0190a3f2-7b1c-7d2e-9a4b-{i:012x}");
                let mut detail = make_detail(
                    &id,
                    DownloadState::AwaitingRefresh,
                    1024,
                    if i == 0 {
                        Some("https://example.com/page")
                    } else if i == 1 {
                        Some("javascript:alert(1)")
                    } else {
                        None
                    },
                );
                detail.summary.filename = format!("archive-{i}.tar.gz");
                rows.push(detail.summary.clone());
                dls.insert(id, detail);
            }
        }
        let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
        let (out_tx, mut out_rx) = mpsc::channel(64);
        let api_c = Arc::clone(&api);
        let task = tokio::spawn(async move {
            run_session(&mut rx, out_tx, api_c, Duration::from_secs(5)).await
        });

        let mut cursor: Option<String> = None;
        let mut total = 0usize;
        let mut rid = 1u32;
        loop {
            let msg = match &cursor {
                None => format!(r#"{{"v":1,"rid":{rid},"op":"list_attention"}}"#),
                Some(c) => format!(r#"{{"v":1,"rid":{rid},"op":"list_attention","cursor":"{c}"}}"#),
            };
            rid += 1;
            let mut b = u32::try_from(msg.len()).unwrap().to_le_bytes().to_vec();
            b.extend_from_slice(msg.as_bytes());
            tx.write_all(&b).await.unwrap();
            let raw = out_rx.recv().await.unwrap();
            assert!(
                raw.len() <= MAX_OUT,
                "frame exceeded MAX_OUT: {}",
                raw.len()
            );
            let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            let items = v["items"].as_array().unwrap();
            if total == 0 {
                assert_eq!(items[0]["host"], "cdn.example.com");
                assert_eq!(items[0]["referrer"], "https://example.com/page");
                assert!(items[1].get("referrer").is_none());
            }
            total += items.len();
            cursor = v["next_cursor"].as_str().map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(total, 5000);
        tx.shutdown().await.unwrap();
        let _ = task.await.unwrap();
    }

    #[tokio::test]
    async fn refresh_409_propagates_mismatch_code_and_rate_limit_preserves_status() {
        let api = Arc::new(MockDaemon::new());
        *api.refresh_result.lock().unwrap() = Some(Err(IpcError::Api {
            status: 409,
            code: DaemonErrCode::RefreshIdentityMismatch,
            message: "etag mismatch".to_owned(),
            retryable: false,
        }));
        let id = "0190a3f2-7b1c-7d2e-9a4b-000000000001";
        let mut frames = vec![format!(
            r#"{{"v":1,"rid":1,"op":"refresh","id":"{id}","new_url":"https://cdn.example.com/new.bin","consent":{{"cookies":false,"authorization":false}}}}"#
        )];
        for i in 2..=25u32 {
            frames.push(format!(
                r#"{{"v":1,"rid":{i},"op":"enqueue","source":"linkgrabber","items":[{{"url":"https://cdn.example.com/{i}.bin","consent":{{"cookies":false,"authorization":false}}}}]}}"#
            ));
        }
        frames.push(r#"{"v":1,"rid":99,"op":"status"}"#.to_owned());
        let refs: Vec<&str> = frames.iter().map(String::as_str).collect();
        let (_, out) = run_frames(api, &refs).await;

        let refresh_resp = out.iter().find(|v| v["rid"] == 1).unwrap();
        assert_eq!(refresh_resp["error"]["code"], "daemon_error");
        assert_eq!(refresh_resp["error"]["http"], 409);
        assert_eq!(
            refresh_resp["error"]["daemon_code"],
            "RefreshIdentityMismatch"
        );

        let saw_rate_limited = out.iter().any(|v| v["error"]["code"] == "rate_limited");
        assert!(saw_rate_limited, "expected rate_limited on enqueue burst");
        let status_resp = out.iter().find(|v| v["rid"] == 99).unwrap();
        assert_eq!(status_resp["ok"], true);
    }

    #[tokio::test]
    async fn event_bridge_emits_online_lagged_attention_and_offline() {
        let api = Arc::new(MockDaemon::new());
        {
            let mut rows = api.attention_rows.lock().unwrap();
            for i in 0..8u32 {
                let id = format!("0190a3f2-7b1c-7d2e-9a4b-{i:012x}");
                rows.push(make_detail(&id, DownloadState::AwaitingRefresh, 0, None).summary);
            }
            let mut feed = api.feed_events.lock().unwrap();
            feed.push_back(Ok(Some(DownloadEvent::Lagged { missed: 10 })));
            feed.push_back(Ok(None));
        }
        let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
        let (out_tx, mut out_rx) = mpsc::channel(64);
        let api_c = Arc::clone(&api);
        let task = tokio::spawn(async move {
            run_session(&mut rx, out_tx, api_c, Duration::from_secs(5)).await
        });

        let sub = r#"{"v":1,"rid":1,"op":"subscribe"}"#;
        let mut b = u32::try_from(sub.len()).unwrap().to_le_bytes().to_vec();
        b.extend_from_slice(sub.as_bytes());
        tx.write_all(&b).await.unwrap();

        let mut events = Vec::new();
        for _ in 0..5 {
            let raw = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(raw.len() <= MAX_EVENT_FRAME_BYTES);
            events.push(serde_json::from_slice::<serde_json::Value>(&raw).unwrap());
        }
        assert!(
            events
                .iter()
                .any(|e| e["event"] == "daemon_state" && e["state"] == "online")
        );
        assert!(events.iter().any(|e| e["event"] == "summary"));
        let attn = events.iter().find(|e| e["event"] == "attention").unwrap();
        assert!(attn["items"].as_array().unwrap().len() <= MAX_ATTENTION_EVENT_ITEMS);
        assert!(
            events
                .iter()
                .any(|e| e["event"] == "daemon_state" && e["state"] == "offline")
        );

        tx.shutdown().await.unwrap();
        let _ = task.await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines, clippy::items_after_statements)]
    async fn state_changed_awaiting_refresh_emits_attention_and_abort_handles_409_and_transient() {
        struct ScriptedAbortDaemon {
            inner: MockDaemon,
            cancel_err: Mutex<Option<IpcError>>,
        }
        impl DaemonApi for ScriptedAbortDaemon {
            fn health(&self) -> BoxFut<'_, Result<HealthResponse, IpcError>> {
                self.inner.health()
            }
            fn stats(&self) -> BoxFut<'_, Result<DownloadStatsResponse, IpcError>> {
                self.inner.stats()
            }
            fn get_settings(&self) -> BoxFut<'_, Result<SettingsView, IpcError>> {
                self.inner.get_settings()
            }
            fn enqueue(
                &self,
                req: &EnqueueRequest,
            ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
                self.inner.enqueue(req)
            }
            fn get_download(&self, id: &str) -> BoxFut<'_, Result<DownloadDetail, IpcError>> {
                self.inner.get_download(id)
            }
            fn list_attention(
                &self,
                limit: u32,
                cursor: Option<&str>,
            ) -> BoxFut<'_, Result<ListDownloadsResponse, IpcError>> {
                self.inner.list_attention(limit, cursor)
            }
            fn cancel(&self, id: &str, delete_partial: bool) -> BoxFut<'_, Result<(), IpcError>> {
                if let Some(err) = self.cancel_err.lock().unwrap().take() {
                    return Box::pin(async move { Err(err) });
                }
                self.inner.cancel(id, delete_partial)
            }
            fn delete_download(
                &self,
                id: &str,
                delete_file: bool,
            ) -> BoxFut<'_, Result<(), IpcError>> {
                self.inner.delete_download(id, delete_file)
            }
            fn refresh(
                &self,
                id: &str,
                req: &RefreshRequest,
            ) -> BoxFut<'_, Result<RefreshResponse, IpcError>> {
                self.inner.refresh(id, req)
            }
            fn pause_all(&self) -> BoxFut<'_, Result<u32, IpcError>> {
                self.inner.pause_all()
            }
            fn inspect_stream(
                &self,
                req: &StreamInspectRequest,
            ) -> BoxFut<'_, Result<StreamInspectResponse, IpcError>> {
                self.inner.inspect_stream(req)
            }
            fn enqueue_stream(
                &self,
                req: &StreamEnqueueRequest,
            ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
                self.inner.enqueue_stream(req)
            }
            fn enqueue_media(
                &self,
                req: &MediaEnqueueRequest,
            ) -> BoxFut<'_, Result<EnqueueResponse, IpcError>> {
                self.inner.enqueue_media(req)
            }
            fn inspect_media(
                &self,
                req: &MediaInspectRequest,
            ) -> BoxFut<'_, Result<MediaInspectResponse, IpcError>> {
                self.inner.inspect_media(req)
            }
            fn resume_all(&self, r: bool) -> BoxFut<'_, Result<u32, IpcError>> {
                self.inner.resume_all(r)
            }
            fn subscribe_events(
                &self,
                ms: u64,
            ) -> BoxFut<'_, Result<Box<dyn EventFeed>, IpcError>> {
                self.inner.subscribe_events(ms)
            }
            fn start_daemon(&self) -> BoxFut<'_, Result<DaemonState, ErrorCode>> {
                self.inner.start_daemon()
            }
        }
        async fn write_msg(tx: &mut tokio::io::DuplexStream, s: String) {
            let mut v = u32::try_from(s.len()).unwrap().to_le_bytes().to_vec();
            v.extend_from_slice(s.as_bytes());
            tx.write_all(&v).await.unwrap();
        }

        // 1. StateChanged leaving AwaitingRefresh emits attention snapshot.
        let api = Arc::new(MockDaemon::new());
        {
            let mut feed = api.feed_events.lock().unwrap();
            feed.push_back(Ok(Some(DownloadEvent::StateChanged {
                id: "0190a3f2-7b1c-7d2e-9a4b-000000000001".to_owned(),
                from: DownloadState::AwaitingRefresh,
                to: DownloadState::Paused,
                ts_ms: 1,
            })));
            feed.push_back(Ok(None));
        }
        let (mut tx, mut rx) = tokio::io::duplex(64 * 1024);
        let (out_tx, mut out_rx) = mpsc::channel(64);
        let api_c = Arc::clone(&api);
        let task = tokio::spawn(async move {
            run_session(&mut rx, out_tx, api_c, Duration::from_secs(5)).await
        });
        write_msg(&mut tx, r#"{"v":1,"rid":1,"op":"subscribe"}"#.to_owned()).await;
        let mut saw_attn = false;
        for _ in 0..4 {
            let raw = tokio::time::timeout(Duration::from_secs(2), out_rx.recv())
                .await
                .unwrap()
                .unwrap();
            let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            if v["event"] == "attention" {
                saw_attn = true;
            }
        }
        assert!(
            saw_attn,
            "StateChanged from AwaitingRefresh must emit attention"
        );
        tx.shutdown().await.unwrap();
        let _ = task.await.unwrap();

        // 2. AbortHandoff: 409 on cancel still deletes; transient error keeps id uncommitted.
        let s_api = Arc::new(ScriptedAbortDaemon {
            inner: MockDaemon::new(),
            cancel_err: Mutex::new(Some(IpcError::Api {
                status: 409,
                code: DaemonErrCode::Conflict,
                message: "already terminal".to_owned(),
                retryable: false,
            })),
        });
        let (mut tx2, mut rx2) = tokio::io::duplex(64 * 1024);
        let (reply_tx, mut reply_rx) = mpsc::channel(64);
        let s_c = Arc::clone(&s_api);
        let task2 = tokio::spawn(async move {
            run_session(&mut rx2, reply_tx, s_c, Duration::from_secs(5)).await
        });
        write_msg(&mut tx2, r#"{"v":1,"rid":1,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/409.bin","consent":{"cookies":false,"authorization":false}}]}"#.to_owned()).await;
        let r1: serde_json::Value =
            serde_json::from_slice(&reply_rx.recv().await.unwrap()).unwrap();
        let id_409 = r1["accepted"][0]["id"].as_str().unwrap().to_owned();
        write_msg(
            &mut tx2,
            format!(r#"{{"v":1,"rid":2,"op":"abort_handoff","id":"{id_409}"}}"#),
        )
        .await;
        let r2: serde_json::Value =
            serde_json::from_slice(&reply_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r2["aborted"], true);
        assert_eq!(s_api.inner.deleted.lock().unwrap().len(), 1);

        // Transient error on cancel re-inserts id so EOF cleanup retries it.
        write_msg(&mut tx2, r#"{"v":1,"rid":3,"op":"enqueue","source":"intercept","items":[{"url":"https://cdn.example.com/tmp.bin","consent":{"cookies":false,"authorization":false}}]}"#.to_owned()).await;
        let r3: serde_json::Value =
            serde_json::from_slice(&reply_rx.recv().await.unwrap()).unwrap();
        let id_tmp = r3["accepted"][0]["id"].as_str().unwrap().to_owned();
        *s_api.cancel_err.lock().unwrap() = Some(IpcError::DaemonUnavailable("flap".to_owned()));
        write_msg(
            &mut tx2,
            format!(r#"{{"v":1,"rid":4,"op":"abort_handoff","id":"{id_tmp}"}}"#),
        )
        .await;
        let r4: serde_json::Value =
            serde_json::from_slice(&reply_rx.recv().await.unwrap()).unwrap();
        assert_eq!(r4["error"]["code"], "daemon_offline");
        tx2.shutdown().await.unwrap();
        let _ = task2.await.unwrap();
        assert!(
            s_api
                .inner
                .cancelled
                .lock()
                .unwrap()
                .iter()
                .any(|(id, _)| id == &id_tmp),
            "EOF cleanup must retry transient abort_handoff id"
        );
    }

    #[test]
    fn side_config_trust_rejects_invalid_configs_and_accepts_valid() {
        let dir = tempfile::TempDir::new().unwrap();
        let daemon_name = if cfg!(windows) {
            "downdeck-daemon.exe"
        } else {
            "downdeck-daemon"
        };
        let daemon_path = dir.path().join(daemon_name);
        std::fs::write(&daemon_path, b"stub").unwrap();
        let wrong_path = dir.path().join("other.exe");
        std::fs::write(&wrong_path, b"stub").unwrap();
        let cfg = dir.path().join("downdeck-native-host.json");

        // Reject > 4 KiB.
        std::fs::write(&cfg, "x".repeat(4097)).unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Reject duplicate keys.
        let valid_json = serde_json::json!({ "schema": 1, "daemon_exe": daemon_path }).to_string();
        let dup = format!(
            r#"{{"schema":1,"schema":1,"daemon_exe":{}}}"#,
            serde_json::to_string(&daemon_path).unwrap()
        );
        std::fs::write(&cfg, dup).unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Reject schema != 1.
        std::fs::write(
            &cfg,
            serde_json::json!({ "schema": 2, "daemon_exe": daemon_path }).to_string(),
        )
        .unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Reject unknown field.
        std::fs::write(
            &cfg,
            serde_json::json!({ "schema": 1, "daemon_exe": daemon_path, "extra": true })
                .to_string(),
        )
        .unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Reject relative path.
        std::fs::write(
            &cfg,
            serde_json::json!({ "schema": 1, "daemon_exe": daemon_name }).to_string(),
        )
        .unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Reject wrong filename.
        std::fs::write(
            &cfg,
            serde_json::json!({ "schema": 1, "daemon_exe": wrong_path }).to_string(),
        )
        .unwrap();
        assert!(load_verified_daemon_exe(&cfg).is_err());

        // Valid config accepted.
        std::fs::write(&cfg, valid_json).unwrap();
        let resolved = load_verified_daemon_exe(&cfg).unwrap();
        assert_eq!(resolved.file_name().unwrap(), daemon_name);
    }
}
