//! Shared mock daemon (a real `dm-ipc` server with canned responses) for integration tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use dm_ipc::{
    ApiError, BearerToken, BoxFuture, DaemonService, FileRemoval, IpcClient, IpcEndpoint, serve_ipc,
};
use dm_platform::{AppDirs, resolve_app_dirs_with_env};
use dm_protocol::receipt::{RECEIPT_SCHEMA, Receipt};
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    DownloadSummary, EnqueueRequest, EnqueueResponse, FilePresence, HandoffRequest,
    HandoffResponse, HandoffView, HealthResponse, ListDownloadsResponse, ListFilter,
    MetalinkEnqueueRequest, PriorityMode, RefreshRequest, RefreshResponse, RelinkRequest,
    RelinkResponse, ResumeRequest, RoutingRuleSpec, SavedRemoteCreateRequest,
    SavedRemoteListResponse, SavedRemoteView, SearchResponse, SettingsPatch, SettingsView,
    ShutdownRequest, SignatureStatus, SigningKeyCreateRequest, SigningKeyListResponse,
    SigningKeyView, StreamAudioDto, StreamEnqueueRequest, StreamInspectRequest,
    StreamInspectResponse, StreamKind, StreamVariantDto, TorrentEnqueueRequest, VerifyRequest,
    VerifyResponse,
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
    pub version: std::sync::Mutex<String>,
    pub can_restart: std::sync::Mutex<Option<bool>>,
    /// Cancelled by a request to shut down.
    pub ends: std::sync::Mutex<Option<CancellationToken>>,
    pub enqueue_calls: AtomicU32,
    pub delete_calls: std::sync::Mutex<Vec<(String, FileRemoval)>>,
    pub last_enqueued_url: std::sync::Mutex<Option<String>>,
    pub last_enqueued: std::sync::Mutex<Option<EnqueueRequest>>,
    pub last_remote: std::sync::Mutex<Option<SavedRemoteCreateRequest>>,
    pub last_handoff: std::sync::Mutex<Option<(String, HandoffRequest)>>,
    pub last_inspected: std::sync::Mutex<Option<StreamInspectRequest>>,
    pub last_stream: std::sync::Mutex<Option<StreamEnqueueRequest>>,
    pub last_torrent: std::sync::Mutex<Option<TorrentEnqueueRequest>>,
    pub last_metalink: std::sync::Mutex<Option<MetalinkEnqueueRequest>>,
}

impl MockDaemon {
    pub fn new(portable: bool, active: u32) -> Arc<Self> {
        let (tx, _) = broadcast::channel(16);
        Arc::new(Self {
            tx,
            portable,
            active_downloads: AtomicU32::new(active),
            shutdown_calls: AtomicU32::new(0),
            version: std::sync::Mutex::new(env!("CARGO_PKG_VERSION").to_owned()),
            can_restart: std::sync::Mutex::new(Some(true)),
            ends: std::sync::Mutex::new(None),
            enqueue_calls: AtomicU32::new(0),
            delete_calls: std::sync::Mutex::new(Vec::new()),
            last_enqueued_url: std::sync::Mutex::new(None),
            last_enqueued: std::sync::Mutex::new(None),
            last_remote: std::sync::Mutex::new(None),
            last_handoff: std::sync::Mutex::new(None),
            last_inspected: std::sync::Mutex::new(None),
            last_stream: std::sync::Mutex::new(None),
            last_torrent: std::sync::Mutex::new(None),
            last_metalink: std::sync::Mutex::new(None),
        })
    }
}

fn queued() -> EnqueueResponse {
    EnqueueResponse {
        id: SAMPLE_ID.to_owned(),
        state: DownloadState::Queued,
        dedup_warning: None,
    }
}

pub fn sample_remote() -> SavedRemoteView {
    SavedRemoteView {
        id: SAMPLE_ID.to_owned(),
        label: "nas".to_owned(),
        url: "https://nas.example:8443".to_owned(),
        pin_sha256: Some("ab".repeat(32)),
        created_at: 3,
    }
}

pub fn sample_key(name: String) -> SigningKeyView {
    SigningKeyView {
        id: "E7620F1842B4E81F".to_owned(),
        name,
        public_key: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3".to_owned(),
        created_at: 5,
    }
}

pub fn sample_receipt() -> Receipt {
    Receipt {
        schema: RECEIPT_SCHEMA.to_owned(),
        app_version: "0.1.0".to_owned(),
        issued_at: 6,
        completed_at: Some(5),
        filename: "big.iso".to_owned(),
        total_bytes: 1000,
        blake3: "ab".repeat(32),
        sha256: None,
        signature_status: SignatureStatus::None,
        signature_key_id: None,
        source_url: "https://cdn.example.com/big.iso".to_owned(),
        signer_pubkey_b64: String::new(),
        ed25519_signature_b64: String::new(),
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
        error_message: None,
        created_at: 1,
        updated_at: 2,
        completed_at: None,
        pause_reason: None,
        line_place: None,
        max_bps: None,
        queue: None,
        extract: None,
        torrent: None,
    }
}

impl DaemonService for MockDaemon {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>> {
        let portable = self.portable;
        let active = self.active_downloads.load(Ordering::SeqCst);
        let daemon_version = self.version.lock().unwrap().clone();
        let can_restart = *self.can_restart.lock().unwrap();
        Box::pin(async move {
            Ok(HealthResponse {
                api_version: 1,
                daemon_version,
                pid: std::process::id(),
                portable,
                uptime_ms: 42,
                active_downloads: active,
                insecure: false,
                supports_allowed_hosts: true,
                replaced: false,
                can_restart,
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
                effective_max_bps: None,
                throttle_reason: Some(dm_protocol::v1::ThrottleReason::None),
                metered_status: dm_protocol::v1::MeteredStatus::Metered,
            })
        })
    }
    fn request_shutdown(&self, _req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        self.shutdown_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(server) = self.ends.lock().unwrap().take() {
            server.cancel();
        }
        Box::pin(async { Ok(()) })
    }
    fn enqueue(&self, req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        self.enqueue_calls.fetch_add(1, Ordering::SeqCst);
        *self.last_enqueued_url.lock().unwrap() = Some(req.url.clone());
        *self.last_enqueued.lock().unwrap() = Some(req);
        Box::pin(async { Ok(queued()) })
    }
    fn inspect_stream(
        &self,
        req: StreamInspectRequest,
    ) -> BoxFuture<'_, Result<StreamInspectResponse, ApiError>> {
        *self.last_inspected.lock().unwrap() = Some(req);
        Box::pin(async {
            Ok(StreamInspectResponse {
                supported: true,
                kind: Some(StreamKind::Hls),
                variants: vec![StreamVariantDto {
                    id: 3,
                    width: Some(1280),
                    height: Some(720),
                    bandwidth: Some(2_000_000),
                    codecs: None,
                    supported: true,
                }],
                audio: vec![StreamAudioDto {
                    id: 1,
                    name: "English\u{202e}".to_owned(),
                    language: Some("en".to_owned()),
                    default: true,
                }],
                duration_ms: Some(60_000),
                ..StreamInspectResponse::default()
            })
        })
    }
    fn enqueue_stream(
        &self,
        req: StreamEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        *self.last_stream.lock().unwrap() = Some(req);
        Box::pin(async { Ok(queued()) })
    }
    fn enqueue_torrent(
        &self,
        req: TorrentEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        *self.last_torrent.lock().unwrap() = Some(req);
        Box::pin(async { Ok(queued()) })
    }
    fn enqueue_metalink(
        &self,
        req: MetalinkEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        *self.last_metalink.lock().unwrap() = Some(req);
        Box::pin(async { Ok(queued()) })
    }
    fn list_downloads(
        &self,
        _filter: ListFilter,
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
        Box::pin(async move {
            Ok(DownloadDetail {
                summary: DownloadSummary {
                    id,
                    ..sample_summary()
                },
                final_url: Some("https://cdn.example.com/big.iso".to_owned()),
                referrer_url: Some("https://example.com/dl".to_owned()),
                source_title: Some("Big ISO".to_owned()),
                accept_ranges: true,
                etag: Some("\"abc123\"".to_owned()),
                last_modified: None,
                content_type: Some("application/octet-stream".to_owned()),
                expected_checksum: None,
                computed_sha256: None,
                tags: vec!["iso".to_owned()],
                notes: String::new(),
                error_message: None,
                protocol: Some(dm_protocol::v1::ProtocolKind::H2),
                motw_mechanism: Some("Zone.Identifier".to_owned()),
                handoff: None,
                postproc_status: Some("ok".to_owned()),
                postproc_message: None,
                signature: None,
                request_header_names: Vec::new(),
                segments: vec![dm_protocol::v1::SegmentView {
                    segment_id: 0,
                    start_offset: 0,
                    end_offset: 1000,
                    verified_cursor: 250,
                    state: dm_protocol::v1::SegmentState::Active,
                    speed_bps: 1024,
                }],
            })
        })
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
    fn delete_download(
        &self,
        id: String,
        removal: FileRemoval,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        self.delete_calls.lock().unwrap().push((id, removal));
        Box::pin(async { Ok(()) })
    }
    fn refresh(
        &self,
        id: String,
        _req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>> {
        Box::pin(async move {
            Ok(RefreshResponse {
                id,
                verified_by: dm_protocol::v1::RefreshVerificationMethod::Etag,
                state: DownloadState::Queued,
            })
        })
    }
    fn relink(
        &self,
        id: String,
        req: RelinkRequest,
    ) -> BoxFuture<'_, Result<RelinkResponse, ApiError>> {
        Box::pin(async move {
            Ok(RelinkResponse {
                id,
                file_presence: FilePresence::Present,
                final_path: req.new_path,
            })
        })
    }
    fn verify(
        &self,
        _id: String,
        req: VerifyRequest,
    ) -> BoxFuture<'_, Result<VerifyResponse, ApiError>> {
        Box::pin(async move {
            Ok(VerifyResponse {
                matched: true,
                algo: req.algo.unwrap_or(dm_protocol::v1::ChecksumAlgo::Blake3),
                computed_hex: "aa".repeat(32),
                blake3_hex: "aa".repeat(32),
                signature: None,
            })
        })
    }
    fn recent_folders(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::RecentFoldersResponse, ApiError>> {
        Box::pin(async {
            Ok(dm_protocol::v1::RecentFoldersResponse {
                folders: vec!["D:/Downloads".to_owned(), "E:/ISOs".to_owned()],
            })
        })
    }
    fn diagnose(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadDiagnostics, ApiError>> {
        use dm_protocol::v1::{DownloadDiagnostics, SlowAction, SlowCause, SlowEvidence};
        Box::pin(async move {
            Ok(DownloadDiagnostics {
                id,
                state: DownloadState::Running,
                cause: SlowCause::UserSpeedLimit,
                action: Some(SlowAction::ChangeSpeedLimit),
                evidence: SlowEvidence {
                    speed_bps: Some(524_288),
                    limit_bps: Some(524_288),
                    ..SlowEvidence::default()
                },
            })
        })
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
        Box::pin(async {
            Ok(SettingsView {
                default_dest_dir: "D:/Downloads".to_owned(),
                max_concurrent_downloads: 4,
                default_max_conns_per_download: 8,
                write_buffer_mb: 16,
                global_max_bps: None,
                http3_mode: dm_protocol::v1::Http3Mode::Auto,
                overwrite_existing: false,
                sqlite_synchronous_full: false,
                pause_on_metered: false,
                overflow_dir: None,
                queues: Vec::new(),
                watch_dir: None,
                keep_awake: true,
            })
        })
    }
    fn update_settings(
        &self,
        patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        Box::pin(async move {
            Ok(SettingsView {
                default_dest_dir: patch
                    .default_dest_dir
                    .unwrap_or_else(|| "D:/Downloads".to_owned()),
                max_concurrent_downloads: patch.max_concurrent_downloads.unwrap_or(4),
                default_max_conns_per_download: patch.default_max_conns_per_download.unwrap_or(8),
                write_buffer_mb: patch.write_buffer_mb.unwrap_or(16),
                global_max_bps: patch.global_max_bps.flatten(),
                http3_mode: patch.http3_mode.unwrap_or(dm_protocol::v1::Http3Mode::Auto),
                overwrite_existing: patch.overwrite_existing.unwrap_or(false),
                sqlite_synchronous_full: patch.sqlite_synchronous_full.unwrap_or(false),
                pause_on_metered: patch.pause_on_metered.unwrap_or(false),
                keep_awake: patch.keep_awake.unwrap_or(true),
                overflow_dir: patch.overflow_dir.flatten(),
                queues: patch.queues.unwrap_or_default(),
                watch_dir: patch.watch_dir.flatten(),
            })
        })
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
                matched: true,
                rule_id: Some("r1".to_owned()),
                rule_name: Some("ISOs".to_owned()),
                resolved_dest_dir: "D:/ISOs".to_owned(),
                resolved_filename: "ubuntu.iso".to_owned(),
                category: "ISOs".to_owned(),
                priority_mode: PriorityMode::NormalSegmented,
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
    fn list_remotes(&self) -> BoxFuture<'_, Result<SavedRemoteListResponse, ApiError>> {
        Box::pin(async {
            Ok(SavedRemoteListResponse {
                items: vec![sample_remote()],
            })
        })
    }
    fn add_remote(
        &self,
        req: SavedRemoteCreateRequest,
    ) -> BoxFuture<'_, Result<SavedRemoteView, ApiError>> {
        *self.last_remote.lock().unwrap() = Some(req);
        Box::pin(async { Ok(sample_remote()) })
    }
    fn delete_remote(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn list_signing_keys(&self) -> BoxFuture<'_, Result<SigningKeyListResponse, ApiError>> {
        Box::pin(async {
            Ok(SigningKeyListResponse {
                items: vec![sample_key("Publisher".to_owned())],
            })
        })
    }
    fn add_signing_key(
        &self,
        req: SigningKeyCreateRequest,
    ) -> BoxFuture<'_, Result<SigningKeyView, ApiError>> {
        Box::pin(async move { Ok(sample_key(req.name)) })
    }
    fn delete_signing_key(&self, _id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async { Ok(()) })
    }
    fn download_receipt(&self, _id: String) -> BoxFuture<'_, Result<Receipt, ApiError>> {
        Box::pin(async { Ok(sample_receipt()) })
    }
    fn handoff(
        &self,
        id: String,
        req: HandoffRequest,
    ) -> BoxFuture<'_, Result<HandoffResponse, ApiError>> {
        *self.last_handoff.lock().unwrap() = Some((id, req));
        Box::pin(async {
            Ok(HandoffResponse {
                handoff: HandoffView {
                    remote_id: SAMPLE_ID.to_owned(),
                    remote_label: "nas".to_owned(),
                    remote_download_id: "r-1".to_owned(),
                    handed_off_at: 4,
                },
                withheld_headers: vec!["Cookie".to_owned()],
            })
        })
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
