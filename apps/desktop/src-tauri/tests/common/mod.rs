//! Shared mock daemon (a real `dm-ipc` server with canned responses) for integration tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use dm_ipc::{ApiError, BearerToken, BoxFuture, DaemonService, IpcClient, IpcEndpoint, serve_ipc};
use dm_platform::{AppDirs, resolve_app_dirs_with_env};
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    DownloadSummary, EnqueueRequest, EnqueueResponse, FilePresence, HealthResponse,
    ListDownloadsResponse, PriorityMode, RefreshRequest, RefreshResponse, RelinkRequest,
    RelinkResponse, ResumeRequest, RoutingRuleSpec, SearchResponse, SettingsPatch, SettingsView,
    ShutdownRequest, VerifyRequest, VerifyResponse,
};
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

pub const SAMPLE_ID: &str = "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b";

pub struct MockDaemon {
    tx: broadcast::Sender<DownloadEvent>,
    pub portable: bool,
    pub active_downloads: AtomicU32,
    pub shutdown_calls: AtomicU32,
    pub enqueue_calls: AtomicU32,
    pub last_enqueued_url: std::sync::Mutex<Option<String>>,
}

impl MockDaemon {
    pub fn new(portable: bool, active: u32) -> Arc<Self> {
        let (tx, _) = broadcast::channel(16);
        Arc::new(Self {
            tx,
            portable,
            active_downloads: AtomicU32::new(active),
            shutdown_calls: AtomicU32::new(0),
            enqueue_calls: AtomicU32::new(0),
            last_enqueued_url: std::sync::Mutex::new(None),
        })
    }
}

pub fn sample_summary() -> DownloadSummary {
    DownloadSummary {
        id: SAMPLE_ID.to_owned(),
        state: DownloadState::Running,
        original_url: "https://example.com/big.iso".to_owned(),
        filename: "big.iso".to_owned(),
        dest_dir: "D:/Downloads".to_owned(),
        final_path: None,
        total_bytes: Some(1000),
        downloaded_bytes: 250,
        category: "Programs".to_owned(),
        priority_mode: PriorityMode::NormalSegmented,
        file_presence: FilePresence::Present,
        computed_blake3: None,
        error_code: None,
        created_at: 1,
        updated_at: 2,
        completed_at: None,
    }
}

impl DaemonService for MockDaemon {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>> {
        let portable = self.portable;
        let active = self.active_downloads.load(Ordering::SeqCst);
        Box::pin(async move {
            Ok(HealthResponse {
                api_version: 1,
                daemon_version: "0.1.0-mock".to_owned(),
                pid: std::process::id(),
                portable,
                uptime_ms: 42,
                active_downloads: active,
            })
        })
    }
    fn stats(&self) -> BoxFuture<'_, Result<DownloadStatsResponse, ApiError>> {
        Box::pin(async {
            let mut counts_by_state = std::collections::BTreeMap::new();
            counts_by_state.insert("Running".to_owned(), 1);
            let mut counts_by_category = std::collections::BTreeMap::new();
            counts_by_category.insert("Programs".to_owned(), 1);
            Ok(DownloadStatsResponse {
                counts_by_state,
                counts_by_category,
                global_bps: 10_000_000,
                active: 1,
                queued: 0,
            })
        })
    }
    fn request_shutdown(&self, _req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        self.shutdown_calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn enqueue(&self, req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        self.enqueue_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_enqueued_url.lock().unwrap() = Some(req.url);
        Box::pin(async {
            Ok(EnqueueResponse {
                id: SAMPLE_ID.to_owned(),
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
                items: vec![sample_summary()],
                next_cursor: None,
            })
        })
    }
    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>> {
        Box::pin(async move { Err(ApiError::not_found(id)) })
    }
    fn pause(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(3) })
    }
    fn resume(&self, _id: String, _req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn resume_all(&self, _restart: bool) -> BoxFuture<'_, Result<u32, ApiError>> {
        Box::pin(async { Ok(2) })
    }
    fn cancel(&self, _id: String, _req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn delete_download(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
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
    fn delete_rule(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.tx.subscribe()
    }
}

/// A running mock daemon bound to a fresh portable root (unique pipe/socket per test).
pub struct RunningMock {
    pub dir: TempDir,
    pub dirs: AppDirs,
    pub token: BearerToken,
    pub daemon: Arc<MockDaemon>,
    pub shutdown: CancellationToken,
}

impl RunningMock {
    pub fn stop(&self) {
        self.shutdown.cancel();
    }
}

pub fn fresh_dirs() -> (TempDir, AppDirs) {
    let dir = TempDir::new().expect("tempdir");
    let dirs = resolve_app_dirs_with_env(Some(dir.path()), None, None).expect("portable dirs");
    (dir, dirs)
}

/// Writes the token file and starts serving `daemon` for `dirs` (what a real daemon would do).
pub fn start_mock_for(dirs: &AppDirs, daemon: Arc<MockDaemon>) -> (BearerToken, CancellationToken) {
    let endpoint = IpcEndpoint::from_app_dirs(dirs).expect("endpoint");
    let token = BearerToken::generate().expect("token");
    token
        .write_to_file(&IpcEndpoint::token_path(dirs))
        .expect("write token");
    let shutdown = CancellationToken::new();
    tokio::spawn(serve_ipc(
        endpoint,
        token.clone(),
        daemon as Arc<dyn DaemonService>,
        shutdown.clone(),
    ));
    (token, shutdown)
}

pub async fn start_mock(portable: bool, active: u32) -> RunningMock {
    let (dir, dirs) = fresh_dirs();
    let daemon = MockDaemon::new(portable, active);
    let (token, shutdown) = start_mock_for(&dirs, Arc::clone(&daemon));
    // Wait until it answers.
    let client = IpcClient::from_app_dirs(&dirs).expect("client");
    for _ in 0..80 {
        if client.health().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    RunningMock {
        dir,
        dirs,
        token,
        daemon,
        shutdown,
    }
}
