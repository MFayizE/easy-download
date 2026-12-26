//! Shared test support: a mock [`DaemonService`] with an in-memory remote-key table.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use dm_ipc::{ApiError, BoxFuture, DaemonService, RemoteKeyRecord};
use dm_protocol::v1::{
    CancelRequest, DownloadDetail, DownloadEvent, DownloadState, DownloadStatsResponse,
    EnqueueRequest, EnqueueResponse, FilePresence, HealthResponse, ListDownloadsResponse,
    ListFilter, RefreshRequest, RefreshResponse, RelinkRequest, RelinkResponse, ResumeRequest,
    RoutingRuleSpec, SearchResponse, SettingsPatch, SettingsView, ShutdownRequest, VerifyRequest,
    VerifyResponse,
};
use tokio::sync::broadcast;

pub struct MockDaemon {
    pub tx: broadcast::Sender<DownloadEvent>,
    pub keys: Mutex<HashMap<String, RemoteKeyRecord>>,
    pub touches: AtomicUsize,
    pub enqueues: AtomicUsize,
    /// Runs once, after a key record has been read and before the caller receives it.
    pub after_key_lookup: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl MockDaemon {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(64);
        Arc::new(Self {
            tx,
            keys: Mutex::new(HashMap::new()),
            touches: AtomicUsize::new(0),
            enqueues: AtomicUsize::new(0),
            after_key_lookup: Mutex::new(None),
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
                supports_allowed_hosts: true,
                replaced: false,
                can_restart: Some(true),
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
        _filter: ListFilter,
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
        _removal: dm_ipc::FileRemoval,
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
        if let Some(hook) = self.after_key_lookup.lock().unwrap().take() {
            hook();
        }
        Box::pin(async move { Ok(r) })
    }
    fn remote_key_touch(&self, _id8: String, _now_ms: i64) -> BoxFuture<'_, Result<(), ApiError>> {
        self.touches.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
    fn download_peers(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadPeersResponse, ApiError>> {
        use dm_protocol::v1::{DownloadPeersResponse, PeerInfoView, WebSeedStatusView};
        Box::pin(async move {
            Ok(DownloadPeersResponse {
                id,
                is_torrent: true,
                peer_count: 2,
                peers: vec![
                    PeerInfoView {
                        addr: "203.0.113.7:6881".to_owned(),
                        bytes_downloaded: 4096,
                        bytes_uploaded: 0,
                        connected: true,
                        evicted: false,
                    },
                    PeerInfoView {
                        addr: "198.51.100.9:51413".to_owned(),
                        bytes_downloaded: 0,
                        bytes_uploaded: 0,
                        connected: true,
                        evicted: true,
                    },
                ],
                peers_redacted: false,
                bytes_from_peers: 4096,
                bytes_from_webseeds: 1024,
                webseeds: vec![WebSeedStatusView {
                    host: "mirror.example.org".to_owned(),
                    bytes_downloaded: 1024,
                    evicted: false,
                }],
            })
        })
    }
    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.tx.subscribe()
    }
}
