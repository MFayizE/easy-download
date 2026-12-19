use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dm_core::error::{CoreError, DbError, NetError, StorageError};
use dm_core::refresh::{
    RemoteProbeIdentity, ResumeDecision, SavedDownloadIdentity, SmartRefreshDecision,
    evaluate_smart_refresh, validate_resume_probe, verify_smart_refresh_sample,
};
use dm_core::router::RuleRouter;
use dm_core::sanitize::resolve_safe_dest;
use dm_core::scheduler::{AdaptiveController, BLOCK_SIZE, SegmentPlan};
use dm_core::traits::{
    FileAllocationSpec, IntegrityVerifier as _, MetadataStore as _, OriginInfo, ProbeRequest,
    RangeRequest, RouteInput, SegmentCheckpoint, SmartRouter as _, StorageBackend as _,
};
use dm_db::{NewDownloadRecord, ProbeMetadataUpdate, SqliteStore};
use dm_ipc::{ApiError, BoxFuture, DaemonService};
use dm_net::{SecureHttpTransport, validate_request_url};
use dm_protocol::v1::{
    CancelRequest, ChecksumAlgo, DownloadDetail, DownloadEvent, DownloadProgressItem,
    DownloadState, EnqueueRequest, EnqueueResponse, FilePresence, HealthResponse, Http3Mode,
    ListDownloadsResponse, ProxySpec, RefreshRequest, RefreshResponse, RefreshVerificationMethod,
    RelinkRequest, RelinkResponse, ResumeRequest, RoutingRuleSpec, SearchResponse, SegmentProgress,
    SettingsPatch, SettingsView, ShutdownRequest, VerifyRequest, VerifyResponse,
};
use dm_protocol::{ErrorCode, Redacted};
use dm_storage::integrity::LocalIntegrityVerifier;
use dm_storage::storage::CoalescedPositionedStorage;
use http::StatusCode;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

const SETTINGS_DB_KEY: &str = "global_settings_v1";
/// Periodic checkpoint byte threshold (`8 MiB`).
const CHECKPOINT_BYTES_THRESHOLD: u64 = 8 * 1024 * 1024;
/// Periodic checkpoint time threshold (`2 s`).
const CHECKPOINT_TIME_INTERVAL: Duration = Duration::from_secs(2);
/// Bounded event broadcast capacity (`256` frames).
const EVENT_CHANNEL_CAPACITY: usize = 256;

/// Ephemeral, memory-only per-download runtime metadata (never written to SQLite).
#[derive(Clone)]
struct EphemeralJobConfig {
    headers: BTreeMap<String, Redacted<String>>,
    proxy: Option<ProxySpec>,
    allow_private_network: bool,
    max_conns: Option<u8>,
    #[allow(dead_code)]
    max_bps: Option<u64>,
    explicit_dest_dir: Option<PathBuf>,
    explicit_filename: Option<String>,
}

struct RunningTaskEntry {
    cancel: CancellationToken,
    pause_requested: Arc<std::sync::atomic::AtomicBool>,
    handle: JoinHandle<()>,
}

/// Core `ezdl-daemon` orchestrator composing `dm-core`, `dm-net`, `dm-storage`,
/// and `dm-db`, implementing [`DaemonService`] for local IPC.
pub struct DownloadManager {
    store: Arc<SqliteStore>,
    transport: Arc<SecureHttpTransport>,
    storage: Arc<CoalescedPositionedStorage>,
    verifier: LocalIntegrityVerifier,
    events_tx: broadcast::Sender<DownloadEvent>,
    settings: RwLock<SettingsView>,
    ephemeral: Mutex<HashMap<String, EphemeralJobConfig>>,
    running: Mutex<HashMap<String, RunningTaskEntry>>,
    shutdown_token: CancellationToken,
    started_at: Instant,
    portable: bool,
    progress_seq: AtomicU64,
}

impl DownloadManager {
    pub async fn new(
        store: Arc<SqliteStore>,
        transport: Arc<SecureHttpTransport>,
        storage: Arc<CoalescedPositionedStorage>,
        default_dest_dir: PathBuf,
        portable: bool,
        shutdown_token: CancellationToken,
    ) -> Self {
        let default_settings = SettingsView {
            default_dest_dir: default_dest_dir.to_string_lossy().into_owned(),
            max_concurrent_downloads: 4,
            default_max_conns_per_download: 8,
            write_buffer_mb: 16,
            global_max_bps: None,
            http3_mode: Http3Mode::Auto,
            overwrite_existing: false,
            sqlite_synchronous_full: false,
        };

        let loaded_settings = match store.get_setting(SETTINGS_DB_KEY).await {
            Ok(Some(json)) => {
                serde_json::from_str::<SettingsView>(&json).unwrap_or(default_settings)
            }
            _ => default_settings,
        };

        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Self {
            store,
            transport,
            storage,
            verifier: LocalIntegrityVerifier,
            events_tx,
            settings: RwLock::new(loaded_settings),
            ephemeral: Mutex::new(HashMap::new()),
            running: Mutex::new(HashMap::new()),
            shutdown_token,
            started_at: Instant::now(),
            portable,
            progress_seq: AtomicU64::new(1),
        }
    }

    pub fn store(&self) -> &Arc<SqliteStore> {
        &self.store
    }

    /// Gracefully drains all active download tasks (`dirty = 0`, flushed to disk
    /// and SQLite WAL truncated) within `timeout`.
    pub async fn drain_for_shutdown(&self, timeout: Duration) {
        self.shutdown_token.cancel();

        let entries: Vec<(String, RunningTaskEntry)> = {
            if let Ok(mut guard) = self.running.lock() {
                guard.drain().collect()
            } else {
                Vec::new()
            }
        };

        for (_, entry) in &entries {
            entry.pause_requested.store(true, Ordering::SeqCst);
            entry.cancel.cancel();
        }

        let _ = tokio::time::timeout(timeout, async {
            for (_, entry) in entries {
                let _ = entry.handle.await;
            }
        })
        .await;

        if let Ok(mut eph) = self.ephemeral.lock() {
            eph.clear();
        }

        if let Err(err) = self.store.shutdown().await {
            warn!(error = %err, "SQLite WAL truncate shutdown returned error");
        }
    }

    fn current_settings(&self) -> SettingsView {
        self.settings.read().map_or_else(
            |_| SettingsView {
                default_dest_dir: ".".to_owned(),
                max_concurrent_downloads: 4,
                default_max_conns_per_download: 8,
                write_buffer_mb: 16,
                global_max_bps: None,
                http3_mode: Http3Mode::Auto,
                overwrite_existing: false,
                sqlite_synchronous_full: false,
            },
            |g| g.clone(),
        )
    }

    fn emit(&self, event: DownloadEvent) {
        let _ = self.events_tx.send(event);
    }

    fn emit_state_change(&self, id: &str, from: DownloadState, to: DownloadState) {
        self.emit(DownloadEvent::StateChanged {
            id: id.to_owned(),
            from,
            to,
            ts_ms: now_epoch_ms(),
        });
    }

    fn scrub_ephemeral(&self, id: &str) {
        if let Ok(mut guard) = self.ephemeral.lock() {
            guard.remove(id);
        }
    }

    fn spawn_download_runner(self: &Arc<Self>, id: String, restart_from_zero: bool) {
        let cancel = self.shutdown_token.child_token();
        let pause_requested = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mgr = Arc::clone(self);
        let id_clone = id.clone();
        let cancel_clone = cancel.clone();
        let pause_clone = Arc::clone(&pause_requested);

        let handle = tokio::spawn(async move {
            Arc::clone(&mgr)
                .run_download_lifecycle(&id_clone, restart_from_zero, cancel_clone, pause_clone)
                .await;
            if let Ok(mut map) = mgr.running.lock() {
                map.remove(&id_clone);
            }
        });

        if let Ok(mut map) = self.running.lock() {
            map.insert(
                id,
                RunningTaskEntry {
                    cancel,
                    pause_requested,
                    handle,
                },
            );
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn run_download_lifecycle(
        self: Arc<Self>,
        id: &str,
        restart_from_zero: bool,
        cancel: CancellationToken,
        pause_requested: Arc<std::sync::atomic::AtomicBool>,
    ) {
        let Ok(detail) = self.store.get_download(id).await else {
            return;
        };
        let settings = self.current_settings();
        let mut eph = self
            .ephemeral
            .lock()
            .ok()
            .and_then(|m| m.get(id).cloned())
            .unwrap_or(EphemeralJobConfig {
                headers: BTreeMap::new(),
                proxy: None,
                allow_private_network: false,
                max_conns: None,
                max_bps: None,
                explicit_dest_dir: None,
                explicit_filename: None,
            });
        if !eph.allow_private_network
            && self
                .store
                .get_setting(&format!("dl_private:{id}"))
                .await
                .ok()
                .flatten()
                .as_deref()
                == Some("true")
        {
            eph.allow_private_network = true;
        }

        let prev_state = detail.summary.state;
        if let Err(err) = self
            .store
            .update_state(id, DownloadState::Probing, true, None, None)
            .await
        {
            warn!(download_id = %id, error = %err, "failed transitioning to Probing");
            return;
        }
        self.emit_state_change(id, prev_state, DownloadState::Probing);

        // 1. Probe URL.
        let probe_res = self
            .transport
            .probe_with_cancel(
                ProbeRequest {
                    url: detail.summary.original_url.clone(),
                    referrer_url: detail.referrer_url.clone(),
                    headers: eph.headers.clone(),
                    proxy: eph.proxy.clone(),
                    allow_private_network: eph.allow_private_network,
                    http3_mode: settings.http3_mode,
                },
                cancel.clone(),
            )
            .await;

        let probe = match probe_res {
            Ok(p) => p,
            Err(NetError::Cancelled) => {
                let _ = self
                    .store
                    .update_state(id, DownloadState::Paused, false, None, None)
                    .await;
                self.emit_state_change(id, DownloadState::Probing, DownloadState::Paused);
                return;
            }
            Err(NetError::AuthExpired { status }) => {
                let _ = self
                    .store
                    .update_state(
                        id,
                        DownloadState::AwaitingRefresh,
                        false,
                        Some(ErrorCode::Unauthorized),
                        Some(format!("signed URL or session expired (HTTP {status})")),
                    )
                    .await;
                self.emit_state_change(id, DownloadState::Probing, DownloadState::AwaitingRefresh);
                self.emit(DownloadEvent::SmartRefreshRequired {
                    download_id: id.to_owned(),
                    original_url: detail.summary.original_url.clone(),
                    referrer_url: detail.referrer_url.clone(),
                    filename: detail.summary.filename.clone(),
                });
                return;
            }
            Err(err) => {
                self.fail_download(
                    id,
                    DownloadState::Probing,
                    err.to_error_code(),
                    err.to_string(),
                    err.is_retryable(),
                )
                .await;
                return;
            }
        };

        // 2. Resume identity validation if durable bytes already exist.
        let (existing_temp, existing_cvs) = self
            .store
            .get_temp_path_and_block_cvs(id)
            .await
            .unwrap_or((None, Vec::new()));

        let mut effective_restart = restart_from_zero;
        if detail.summary.downloaded_bytes > 0 && !restart_from_zero {
            let saved = SavedDownloadIdentity {
                total_bytes: detail.summary.total_bytes,
                durable_bytes: detail.summary.downloaded_bytes,
                etag: detail.etag.clone(),
                last_modified: detail.last_modified.clone(),
            };
            let remote = RemoteProbeIdentity {
                status_code: if probe.accept_ranges { 206 } else { 200 },
                total_bytes: probe.total_bytes,
                accept_ranges: probe.accept_ranges,
                etag: probe.etag.clone(),
                last_modified: probe.last_modified.clone(),
            };
            match validate_resume_probe(&saved, &remote, false) {
                ResumeDecision::ResumeAtOffset => {}
                ResumeDecision::RestartFromZero => effective_restart = true,
                ResumeDecision::RemoteFileChanged { reason } => {
                    self.fail_download(
                        id,
                        DownloadState::Probing,
                        ErrorCode::RemoteFileChanged,
                        reason,
                        false,
                    )
                    .await;
                    return;
                }
            }
        }

        if effective_restart {
            let _ = self.store.reset_progress_for_restart(id).await;
            if let Some(ref tp) = existing_temp {
                let _ = std::fs::remove_file(tp);
            }
        }

        // 3. Smart Router + SafeDestPath resolution.
        let rules = self.store.list_rules().await.unwrap_or_default();
        let router =
            match RuleRouter::new(PathBuf::from(&settings.default_dest_dir), "General", rules) {
                Ok(r) => r,
                Err(err) => {
                    self.fail_download(
                        id,
                        DownloadState::Probing,
                        err.to_error_code(),
                        err.to_string(),
                        false,
                    )
                    .await;
                    return;
                }
            };
        let url_name = filename_from_url(&probe.final_url);
        let raw_name = eph
            .explicit_filename
            .as_deref()
            .or(probe.content_disposition.as_deref())
            .or(url_name.as_deref())
            .unwrap_or(&detail.summary.filename);
        let today = current_date_iso();
        let route = match router.route(&RouteInput {
            url: &probe.final_url,
            raw_filename: raw_name,
            content_type: probe.content_type.as_deref(),
            total_bytes: probe.total_bytes,
            date_iso: &today,
            explicit_dest_dir: eph
                .explicit_dest_dir
                .as_deref()
                .or(Some(Path::new(&detail.summary.dest_dir))),
            requested_priority: Some(detail.summary.priority_mode),
        }) {
            Ok(decision) => decision,
            Err(err) => {
                self.fail_download(
                    id,
                    DownloadState::Probing,
                    err.to_error_code(),
                    err.to_string(),
                    false,
                )
                .await;
                return;
            }
        };

        let safe_dest = route.dest;
        let final_path_str = safe_dest.final_path().to_string_lossy().into_owned();
        let temp_path_str = safe_dest.partial_path().to_string_lossy().into_owned();
        let final_filename = safe_dest.final_path().file_name().map_or_else(
            || detail.summary.filename.clone(),
            |s| s.to_string_lossy().into_owned(),
        );

        if let Err(err) = self
            .store
            .update_probe_metadata(
                id,
                ProbeMetadataUpdate {
                    final_url: probe.final_url.clone(),
                    filename: final_filename.clone(),
                    dest_dir: safe_dest.dest_dir().to_string_lossy().into_owned(),
                    final_path: final_path_str.clone(),
                    temp_path: temp_path_str.clone(),
                    total_bytes: probe.total_bytes,
                    accept_ranges: probe.accept_ranges,
                    etag: probe.etag.clone(),
                    last_modified: probe.last_modified.clone(),
                    content_type: probe.content_type.clone(),
                    category: route.category,
                    priority_mode: route.priority_mode,
                },
            )
            .await
        {
            self.fail_download(
                id,
                DownloadState::Probing,
                err.to_error_code(),
                err.to_string(),
                true,
            )
            .await;
            return;
        }

        // 4. Prepare bounded coalesced storage (.edpart).
        let buf_bytes = usize::from(settings.write_buffer_mb.clamp(4, 32)) * 1024 * 1024;
        let handle = match self
            .storage
            .prepare(FileAllocationSpec {
                download_id: id.to_owned(),
                dest: safe_dest.clone(),
                total_bytes: probe.total_bytes,
                write_buffer_bytes: buf_bytes,
                overwrite_existing: settings.overwrite_existing,
            })
            .await
        {
            Ok(h) => h,
            Err(err) => {
                self.fail_download(
                    id,
                    DownloadState::Probing,
                    err.to_error_code(),
                    err.to_string(),
                    err.is_retryable(),
                )
                .await;
                return;
            }
        };

        let resumed_cvs = if effective_restart {
            Vec::new()
        } else {
            existing_cvs
        };
        if !resumed_cvs.is_empty()
            && let Err(err) = self
                .storage
                .seed_verified_blocks(&handle, resumed_cvs.clone())
                .await
        {
            warn!(download_id = %id, error = %err, "failed seeding resumed block CVs");
        }

        if let Err(err) = self
            .store
            .update_state(id, DownloadState::Running, true, None, None)
            .await
        {
            let _ = self.storage.close_for_pause(handle).await;
            warn!(download_id = %id, error = %err, "failed transitioning to Running");
            return;
        }
        self.emit_state_change(id, DownloadState::Probing, DownloadState::Running);

        // 5. Execute adaptive multi-segment or sequential transfer loop.
        let run_result = self
            .execute_transfer(
                id,
                &detail,
                &probe,
                &handle,
                &eph,
                &settings,
                effective_restart,
                &cancel,
                &pause_requested,
            )
            .await;

        match run_result {
            TransferOutcome::Completed { total_bytes } => {
                let _ = self
                    .store
                    .update_state(id, DownloadState::Verifying, true, None, None)
                    .await;
                self.emit_state_change(id, DownloadState::Running, DownloadState::Verifying);

                let summary = match self.storage.finish_writer_for_finalize(handle).await {
                    Ok(s) => s,
                    Err(err) => {
                        self.fail_download(
                            id,
                            DownloadState::Verifying,
                            err.to_error_code(),
                            err.to_string(),
                            false,
                        )
                        .await;
                        return;
                    }
                };

                // Mandatory W5 causal barrier: persist `computed_blake3` inside SQLite
                // `Finalizing` transaction BEFORE atomic rename executes!
                if let Err(err) = self
                    .store
                    .mark_finalizing_full(id, &summary.blake3_hex, None, Some(&final_path_str))
                    .await
                {
                    self.fail_download(
                        id,
                        DownloadState::Verifying,
                        err.to_error_code(),
                        err.to_string(),
                        true,
                    )
                    .await;
                    return;
                }
                self.emit_state_change(id, DownloadState::Verifying, DownloadState::Finalizing);

                let origin = OriginInfo {
                    host_url: probe.final_url.clone(),
                    referrer_url: detail.referrer_url.clone(),
                    timestamp_secs: now_epoch_secs(),
                };
                let finalized = match self
                    .storage
                    .commit_finalize(
                        summary,
                        safe_dest,
                        origin,
                        detail.expected_checksum.clone(),
                        settings.overwrite_existing,
                    )
                    .await
                {
                    Ok(f) => f,
                    Err(err) => {
                        self.fail_download(
                            id,
                            DownloadState::Finalizing,
                            err.to_error_code(),
                            err.to_string(),
                            false,
                        )
                        .await;
                        return;
                    }
                };

                let completed_size = finalized.total_bytes.max(total_bytes);
                if let Err(err) = self
                    .store
                    .mark_completed(
                        id,
                        &finalized.final_path,
                        completed_size,
                        &finalized.blake3_hex,
                    )
                    .await
                {
                    warn!(download_id = %id, error = %err, "failed committing Completed row");
                    return;
                }

                // Scrub ephemeral auth headers from memory immediately on completion.
                self.scrub_ephemeral(id);
                self.emit_state_change(id, DownloadState::Finalizing, DownloadState::Completed);
                self.emit(DownloadEvent::Completed {
                    id: id.to_owned(),
                    final_path: finalized.final_path,
                    total_bytes: completed_size,
                    blake3_hex: finalized.blake3_hex,
                });
            }
            TransferOutcome::Paused {
                downloaded_bytes,
                segments,
            } => {
                let cvs = self
                    .storage
                    .close_for_pause(handle)
                    .await
                    .unwrap_or_default();
                let _ = self
                    .store
                    .commit_checkpoint(id, downloaded_bytes, &segments, &cvs)
                    .await;
                let _ = self
                    .store
                    .update_state(id, DownloadState::Paused, false, None, None)
                    .await;
                self.emit_state_change(id, DownloadState::Running, DownloadState::Paused);
            }
            TransferOutcome::AwaitingRefresh {
                status,
                downloaded_bytes,
                segments,
            } => {
                let cvs = self
                    .storage
                    .close_for_pause(handle)
                    .await
                    .unwrap_or_default();
                let _ = self
                    .store
                    .commit_checkpoint(id, downloaded_bytes, &segments, &cvs)
                    .await;
                let _ = self
                    .store
                    .update_state(
                        id,
                        DownloadState::AwaitingRefresh,
                        false,
                        Some(ErrorCode::Unauthorized),
                        Some(format!(
                            "signed URL or session expired mid-transfer (HTTP {status})"
                        )),
                    )
                    .await;
                self.emit_state_change(id, DownloadState::Running, DownloadState::AwaitingRefresh);
                self.emit(DownloadEvent::SmartRefreshRequired {
                    download_id: id.to_owned(),
                    original_url: detail.summary.original_url.clone(),
                    referrer_url: detail.referrer_url.clone(),
                    filename: final_filename,
                });
            }
            TransferOutcome::Failed {
                code,
                message,
                retryable,
                downloaded_bytes,
                segments,
            } => {
                let cvs = self
                    .storage
                    .close_for_pause(handle)
                    .await
                    .unwrap_or_default();
                if !segments.is_empty() {
                    let _ = self
                        .store
                        .commit_checkpoint(id, downloaded_bytes, &segments, &cvs)
                        .await;
                }
                self.fail_download(id, DownloadState::Running, code, message, retryable)
                    .await;
            }
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn execute_transfer(
        &self,
        id: &str,
        detail: &DownloadDetail,
        probe: &dm_core::traits::ProbeResponse,
        handle: &dm_core::traits::PreparedFileHandle,
        eph: &EphemeralJobConfig,
        settings: &SettingsView,
        restart_from_zero: bool,
        cancel: &CancellationToken,
        pause_requested: &Arc<std::sync::atomic::AtomicBool>,
    ) -> TransferOutcome {
        let use_ranged = probe.accept_ranges && probe.total_bytes.is_some_and(|t| t > 0);
        if !use_ranged {
            return self
                .execute_single_sequential(
                    id,
                    detail,
                    probe,
                    handle,
                    eph,
                    settings,
                    cancel,
                    pause_requested,
                )
                .await;
        }

        let total_bytes = probe.total_bytes.unwrap_or(0);
        let initial_segments: Vec<SegmentCheckpoint> =
            if !restart_from_zero && !detail.segments.is_empty() {
                detail
                    .segments
                    .iter()
                    .map(|s| SegmentCheckpoint {
                        segment_id: s.segment_id,
                        start_offset: s.start_offset,
                        end_offset: s.end_offset,
                        verified_cursor: s.verified_cursor,
                        done: s.verified_cursor >= s.end_offset,
                    })
                    .collect()
            } else {
                let max_conns = eph
                    .max_conns
                    .unwrap_or(settings.default_max_conns_per_download)
                    .clamp(1, 16);
                let ctrl = AdaptiveController::new(
                    probe.accept_ranges,
                    probe.total_bytes,
                    max_conns,
                    probe.ttfb_ms,
                    0,
                );
                let mut plan = SegmentPlan::new(total_bytes, detail.summary.priority_mode);
                let target_workers = ctrl.target_conns();
                while plan.assign_or_split(target_workers, 0).is_some() {}
                plan.segments()
                    .iter()
                    .map(|s| SegmentCheckpoint {
                        segment_id: s.id,
                        start_offset: s.start,
                        end_offset: s.end,
                        verified_cursor: s.verified_cursor,
                        done: s.is_done(),
                    })
                    .collect()
            };

        let shared_segments = Arc::new(Mutex::new(initial_segments));
        let bytes_since_checkpoint = Arc::new(AtomicU64::new(0));
        let last_checkpoint_at = Arc::new(Mutex::new(Instant::now()));

        // Spawn concurrent workers across active segments (bounded by segment count).
        let seg_count = shared_segments.lock().map_or(0, |g| g.len());
        let mut join_set = tokio::task::JoinSet::new();

        for idx in 0..seg_count {
            let seg = {
                let guard = shared_segments.lock().expect("segments lock");
                guard[idx].clone()
            };
            if seg.done || seg.verified_cursor >= seg.end_offset {
                continue;
            }

            let transport = Arc::clone(&self.transport);
            let storage = Arc::clone(&self.storage);
            let store = Arc::clone(&self.store);
            let events_tx = self.events_tx.clone();
            let handle_clone = handle.clone();
            let shared_segs = Arc::clone(&shared_segments);
            let since_cp = Arc::clone(&bytes_since_checkpoint);
            let last_cp = Arc::clone(&last_checkpoint_at);
            let dl_id = id.to_owned();
            let url = probe.final_url.clone();
            let referrer = detail.referrer_url.clone();
            let headers = eph.headers.clone();
            let proxy = eph.proxy.clone();
            let allow_private = eph.allow_private_network;
            let http3_mode = settings.http3_mode;
            let if_range = probe.etag.clone().or_else(|| probe.last_modified.clone());
            let worker_cancel = cancel.child_token();
            let seq_base = self.progress_seq.fetch_add(1, Ordering::Relaxed);

            join_set.spawn(async move {
                let range_start = seg.verified_cursor;
                let range_end_inclusive = seg.end_offset - 1;
                let mut stream = transport
                    .open_range_stream_with_cancel(
                        RangeRequest {
                            url,
                            referrer_url: referrer,
                            headers,
                            proxy,
                            allow_private_network: allow_private,
                            http3_mode,
                            range: Some((range_start, range_end_inclusive)),
                            if_range,
                        },
                        worker_cancel.clone(),
                    )
                    .await?;

                // If server ignored Range on a non-zero offset resume and replied 200 OK, abort safely!
                if range_start > 0 && stream.status_code() == 200 {
                    return Err(NetError::HttpStatus { status: 412 });
                }

                let mut cursor = range_start;
                let protocol = stream.negotiated_protocol();
                let worker_start = Instant::now();
                let mut worker_written: u64 = 0;

                while cursor < seg.end_offset {
                    if worker_cancel.is_cancelled() {
                        return Err(NetError::Cancelled);
                    }
                    let Some(chunk_res) = stream.next_chunk().await else {
                        break;
                    };
                    let mut chunk = chunk_res?;
                    let remaining = seg.end_offset - cursor;
                    if (chunk.len() as u64) > remaining {
                        chunk = chunk.slice(..usize::try_from(remaining).unwrap_or(chunk.len()));
                    }
                    let len = chunk.len() as u64;
                    if len == 0 {
                        continue;
                    }

                    storage
                        .write_chunk(&handle_clone, seg.segment_id, cursor, chunk)
                        .await
                        .map_err(|e| NetError::Transport(e.to_string()))?;

                    cursor = cursor.saturating_add(len);
                    worker_written = worker_written.saturating_add(len);

                    // Advance segment verified_cursor strictly at completed 1 MiB block boundaries
                    // or exact segment completion (maintaining the 1 MiB checkpoint invariant!).
                    let block_aligned_cursor = if cursor >= seg.end_offset {
                        seg.end_offset
                    } else {
                        let aligned = (cursor / BLOCK_SIZE).saturating_mul(BLOCK_SIZE);
                        aligned.max(seg.start_offset)
                    };

                    let snapshot = {
                        if let Ok(mut g) = shared_segs.lock() {
                            if let Some(entry) =
                                g.iter_mut().find(|s| s.segment_id == seg.segment_id)
                            {
                                entry.verified_cursor =
                                    entry.verified_cursor.max(block_aligned_cursor);
                                entry.done = entry.verified_cursor >= entry.end_offset;
                            }
                            g.clone()
                        } else {
                            Vec::new()
                        }
                    };

                    let acc = since_cp.fetch_add(len, Ordering::AcqRel) + len;
                    let time_due = last_cp
                        .lock()
                        .is_ok_and(|t| t.elapsed() >= CHECKPOINT_TIME_INTERVAL);

                    if acc >= CHECKPOINT_BYTES_THRESHOLD || time_due {
                        since_cp.store(0, Ordering::Release);
                        if let Ok(mut t) = last_cp.lock() {
                            *t = Instant::now();
                        }
                        if let Ok(cvs) = storage.flush_and_sync(&handle_clone).await {
                            let dl_bytes: u64 = snapshot
                                .iter()
                                .map(|s| s.verified_cursor.saturating_sub(s.start_offset))
                                .sum();
                            let _ = store
                                .commit_checkpoint(&dl_id, dl_bytes, &snapshot, &cvs)
                                .await;
                            let elapsed_ms = worker_start.elapsed().as_millis().max(1);
                            let bps = worker_written
                                .saturating_mul(1000)
                                .checked_div(u64::try_from(elapsed_ms).unwrap_or(1))
                                .unwrap_or(0);
                            let _ = events_tx.send(DownloadEvent::ProgressBatch(
                                dm_protocol::v1::ProgressBatch {
                                    seq: seq_base,
                                    ts_ms: now_epoch_ms(),
                                    global_bps: bps,
                                    items: vec![DownloadProgressItem {
                                        id: dl_id.clone(),
                                        downloaded_bytes: dl_bytes,
                                        total_bytes: Some(total_bytes),
                                        speed_bps: bps,
                                        eta_secs: total_bytes
                                            .saturating_sub(dl_bytes)
                                            .checked_div(bps),
                                        active_workers: u8::try_from(snapshot.len()).unwrap_or(1),
                                        protocol,
                                        segments: snapshot
                                            .iter()
                                            .map(|s| SegmentProgress {
                                                id: s.segment_id,
                                                start: s.start_offset,
                                                end: s.end_offset,
                                                cursor: s.verified_cursor,
                                                bps,
                                            })
                                            .collect(),
                                    }],
                                },
                            ));
                        }
                    }
                }

                if cursor < seg.end_offset {
                    return Err(NetError::Transport(format!(
                        "segment {} truncated early at {cursor}/{}",
                        seg.segment_id, seg.end_offset
                    )));
                }
                Ok::<(), NetError>(())
            });
        }

        let mut first_err: Option<NetError> = None;
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                        cancel.cancel();
                    }
                }
                Err(join_err) => {
                    if first_err.is_none() {
                        first_err =
                            Some(NetError::Transport(format!("worker panicked: {join_err}")));
                        cancel.cancel();
                    }
                }
            }
        }

        let final_segments = shared_segments
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let downloaded_bytes: u64 = final_segments
            .iter()
            .map(|s| s.verified_cursor.saturating_sub(s.start_offset))
            .sum();

        match first_err {
            None => TransferOutcome::Completed { total_bytes },
            Some(NetError::Cancelled)
                if pause_requested.load(Ordering::SeqCst) || self.shutdown_token.is_cancelled() =>
            {
                TransferOutcome::Paused {
                    downloaded_bytes,
                    segments: final_segments,
                }
            }
            Some(NetError::Cancelled) => TransferOutcome::Paused {
                downloaded_bytes,
                segments: final_segments,
            },
            Some(NetError::AuthExpired { status }) => TransferOutcome::AwaitingRefresh {
                status,
                downloaded_bytes,
                segments: final_segments,
            },
            Some(NetError::HttpStatus { status: 412 }) => TransferOutcome::Failed {
                code: ErrorCode::RemoteFileChanged,
                message: "server returned 200 OK instead of 206 Partial Content on ranged resume"
                    .to_owned(),
                retryable: false,
                downloaded_bytes,
                segments: final_segments,
            },
            Some(err) => TransferOutcome::Failed {
                code: err.to_error_code(),
                message: err.to_string(),
                retryable: err.is_retryable(),
                downloaded_bytes,
                segments: final_segments,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_single_sequential(
        &self,
        id: &str,
        detail: &DownloadDetail,
        probe: &dm_core::traits::ProbeResponse,
        handle: &dm_core::traits::PreparedFileHandle,
        eph: &EphemeralJobConfig,
        settings: &SettingsView,
        cancel: &CancellationToken,
        pause_requested: &Arc<std::sync::atomic::AtomicBool>,
    ) -> TransferOutcome {
        let mut stream = match self
            .transport
            .open_range_stream_with_cancel(
                RangeRequest {
                    url: probe.final_url.clone(),
                    referrer_url: detail.referrer_url.clone(),
                    headers: eph.headers.clone(),
                    proxy: eph.proxy.clone(),
                    allow_private_network: eph.allow_private_network,
                    http3_mode: settings.http3_mode,
                    range: None,
                    if_range: None,
                },
                cancel.clone(),
            )
            .await
        {
            Ok(s) => s,
            Err(NetError::Cancelled) => {
                return TransferOutcome::Paused {
                    downloaded_bytes: 0,
                    segments: Vec::new(),
                };
            }
            Err(NetError::AuthExpired { status }) => {
                return TransferOutcome::AwaitingRefresh {
                    status,
                    downloaded_bytes: 0,
                    segments: Vec::new(),
                };
            }
            Err(err) => {
                return TransferOutcome::Failed {
                    code: err.to_error_code(),
                    message: err.to_string(),
                    retryable: err.is_retryable(),
                    downloaded_bytes: 0,
                    segments: Vec::new(),
                };
            }
        };

        let mut offset: u64 = 0;
        while let Some(chunk_res) = stream.next_chunk().await {
            if cancel.is_cancelled() {
                let _ = pause_requested.load(Ordering::SeqCst);
                return TransferOutcome::Paused {
                    downloaded_bytes: offset,
                    segments: Vec::new(),
                };
            }
            match chunk_res {
                Ok(chunk) => {
                    let len = chunk.len() as u64;
                    if let Err(err) = self.storage.write_chunk(handle, 0, offset, chunk).await {
                        return TransferOutcome::Failed {
                            code: err.to_error_code(),
                            message: err.to_string(),
                            retryable: err.is_retryable(),
                            downloaded_bytes: offset,
                            segments: Vec::new(),
                        };
                    }
                    offset = offset.saturating_add(len);
                }
                Err(NetError::Cancelled) => {
                    return TransferOutcome::Paused {
                        downloaded_bytes: offset,
                        segments: Vec::new(),
                    };
                }
                Err(err) => {
                    return TransferOutcome::Failed {
                        code: err.to_error_code(),
                        message: err.to_string(),
                        retryable: err.is_retryable(),
                        downloaded_bytes: offset,
                        segments: Vec::new(),
                    };
                }
            }
        }
        let _ = id;
        TransferOutcome::Completed {
            total_bytes: offset,
        }
    }

    async fn fail_download(
        &self,
        id: &str,
        from: DownloadState,
        code: ErrorCode,
        message: String,
        retryable: bool,
    ) {
        let _ = self
            .store
            .update_state(
                id,
                DownloadState::Failed,
                false,
                Some(code),
                Some(message.clone()),
            )
            .await;
        self.emit_state_change(id, from, DownloadState::Failed);
        self.emit(DownloadEvent::DownloadFailed {
            id: id.to_owned(),
            code,
            message,
            retryable,
        });
    }
}

enum TransferOutcome {
    Completed {
        total_bytes: u64,
    },
    Paused {
        downloaded_bytes: u64,
        segments: Vec<SegmentCheckpoint>,
    },
    AwaitingRefresh {
        status: u16,
        downloaded_bytes: u64,
        segments: Vec<SegmentCheckpoint>,
    },
    Failed {
        code: ErrorCode,
        message: String,
        retryable: bool,
        downloaded_bytes: u64,
        segments: Vec<SegmentCheckpoint>,
    },
}

/// Local newtype adapter implementing [`DaemonService`] around `Arc<DownloadManager>`.
#[derive(Clone)]
pub struct DaemonServiceAdapter(pub Arc<DownloadManager>);

impl DaemonService for DaemonServiceAdapter {
    fn health(&self) -> BoxFuture<'_, Result<HealthResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let active = mgr
                .running
                .lock()
                .map_or(0, |m| u32::try_from(m.len()).unwrap_or(u32::MAX));
            Ok(HealthResponse {
                api_version: 1,
                daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
                pid: std::process::id(),
                portable: mgr.portable,
                uptime_ms: u64::try_from(mgr.started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
                active_downloads: active,
            })
        })
    }

    fn request_shutdown(&self, _req: ShutdownRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        let token = self.0.shutdown_token.clone();
        Box::pin(async move {
            info!("IPC shutdown requested; cancelling daemon root token");
            token.cancel();
            Ok(())
        })
    }

    fn enqueue(&self, req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let parsed_url = validate_request_url(&req.url, req.allow_private_network)
                .map_err(net_to_api_error)?;
            let settings = mgr.current_settings();

            let dedup_warning = mgr
                .store
                .find_dedup_match(
                    Some(&req.url),
                    req.expected_checksum
                        .as_ref()
                        .filter(|c| c.algo == ChecksumAlgo::Blake3)
                        .map(|c| c.hex.as_str()),
                )
                .await
                .map_err(db_to_api_error)?;

            let dest_dir = req
                .dest_dir
                .as_deref()
                .map_or_else(|| PathBuf::from(&settings.default_dest_dir), PathBuf::from);
            let url_name = filename_from_url(parsed_url.as_str());
            let raw_filename = req
                .filename
                .as_deref()
                .or(url_name.as_deref())
                .unwrap_or("download.bin");
            let safe_initial = resolve_safe_dest(&dest_dir, raw_filename)
                .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;

            let initial_state = if req.start_paused {
                DownloadState::Paused
            } else {
                DownloadState::Queued
            };

            let id = mgr
                .store
                .insert_download(NewDownloadRecord {
                    id: None,
                    state: initial_state,
                    scheme: parsed_url.scheme().to_owned(),
                    original_url: req.url.clone(),
                    referrer_url: req.referrer_url.clone(),
                    source_title: req.source_title.clone(),
                    filename: safe_initial.final_path().file_name().map_or_else(
                        || "download.bin".to_owned(),
                        |s| s.to_string_lossy().into_owned(),
                    ),
                    dest_dir: safe_initial.dest_dir().to_string_lossy().into_owned(),
                    final_path: Some(safe_initial.final_path().to_string_lossy().into_owned()),
                    temp_path: Some(safe_initial.partial_path().to_string_lossy().into_owned()),
                    total_bytes: None,
                    priority_mode: req.priority_mode,
                    expected_checksum: req.expected_checksum.clone(),
                    category: "General".to_owned(),
                    tags: req.tags.clone(),
                    notes: req.notes.clone().unwrap_or_default(),
                })
                .await
                .map_err(db_to_api_error)?;

            // Store ephemeral headers & runtime options strictly in memory (zero SQLite persistence!).
            if req.allow_private_network {
                let _ = mgr
                    .store
                    .set_setting(&format!("dl_private:{id}"), "true".to_owned())
                    .await;
            }
            if let Ok(mut map) = mgr.ephemeral.lock() {
                map.insert(
                    id.clone(),
                    EphemeralJobConfig {
                        headers: req.headers,
                        proxy: req.proxy,
                        allow_private_network: req.allow_private_network,
                        max_conns: req.max_conns,
                        max_bps: req.max_bps,
                        explicit_dest_dir: req.dest_dir.map(PathBuf::from),
                        explicit_filename: req.filename,
                    },
                );
            }

            if !req.start_paused {
                mgr.spawn_download_runner(id.clone(), false);
            }

            Ok(EnqueueResponse {
                id,
                state: initial_state,
                dedup_warning,
            })
        })
    }

    fn list_downloads(
        &self,
        state: Option<DownloadState>,
        category: Option<String>,
        limit: u32,
        cursor: Option<String>,
    ) -> BoxFuture<'_, Result<ListDownloadsResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let items = mgr
                .store
                .list_downloads(state, category.as_deref(), limit, cursor.as_deref())
                .await
                .map_err(db_to_api_error)?;
            let next_cursor = if items.len() == usize::try_from(limit).unwrap_or(0) {
                items.last().map(|d| d.id.clone())
            } else {
                None
            };
            Ok(ListDownloadsResponse { items, next_cursor })
        })
    }

    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            if detail.summary.state == DownloadState::Completed {
                let presence = mgr
                    .store
                    .refresh_file_presence(&id)
                    .await
                    .unwrap_or(detail.summary.file_presence);
                detail.summary.file_presence = presence;
            }
            Ok(detail)
        })
    }

    fn pause(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let running = mgr.running.lock().ok().and_then(|mut m| m.remove(&id));
            if let Some(entry) = running {
                entry.pause_requested.store(true, Ordering::SeqCst);
                entry.cancel.cancel();
                let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
                Ok(())
            } else {
                let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
                if detail.summary.state != DownloadState::Paused {
                    mgr.store
                        .update_state(&id, DownloadState::Paused, false, None, None)
                        .await
                        .map_err(db_to_api_error)?;
                    mgr.emit_state_change(&id, detail.summary.state, DownloadState::Paused);
                }
                Ok(())
            }
        })
    }

    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let entries: Vec<(String, RunningTaskEntry)> = mgr
                .running
                .lock()
                .ok()
                .map(|mut m| m.drain().collect())
                .unwrap_or_default();
            let count = u32::try_from(entries.len()).unwrap_or(u32::MAX);
            for (_, entry) in &entries {
                entry.pause_requested.store(true, Ordering::SeqCst);
                entry.cancel.cancel();
            }
            for (_, entry) in entries {
                let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
            }
            Ok(count)
        })
    }

    fn resume(&self, id: String, req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            match detail.summary.state {
                DownloadState::Paused | DownloadState::Failed | DownloadState::Queued => {
                    if mgr.running.lock().is_ok_and(|m| m.contains_key(&id)) {
                        return Ok(());
                    }
                    mgr.spawn_download_runner(id, req.restart_from_zero);
                    Ok(())
                }
                other => Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    format!("cannot resume download in state {other:?}"),
                )),
            }
        })
    }

    fn resume_all(&self, restart_from_zero: bool) -> BoxFuture<'_, Result<u32, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let paused = mgr
                .store
                .list_downloads(Some(DownloadState::Paused), None, 500, None)
                .await
                .map_err(db_to_api_error)?;
            let mut started = 0u32;
            for item in paused {
                if !mgr.running.lock().is_ok_and(|m| m.contains_key(&item.id)) {
                    mgr.spawn_download_runner(item.id, restart_from_zero);
                    started += 1;
                }
            }
            Ok(started)
        })
    }

    fn cancel(&self, id: String, req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let running = mgr.running.lock().ok().and_then(|mut m| m.remove(&id));
            if let Some(entry) = running {
                entry.cancel.cancel();
                let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
            }
            let (temp_path, _) = mgr
                .store
                .get_temp_path_and_block_cvs(&id)
                .await
                .map_err(db_to_api_error)?;
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;

            mgr.scrub_ephemeral(&id);
            if req.delete_partial
                && let Some(tp) = temp_path
            {
                let _ = std::fs::remove_file(tp);
            }
            mgr.store
                .update_state(&id, DownloadState::Cancelled, false, None, None)
                .await
                .map_err(db_to_api_error)?;
            mgr.emit_state_change(&id, detail.summary.state, DownloadState::Cancelled);
            Ok(())
        })
    }

    fn delete_download(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let running = mgr.running.lock().ok().and_then(|mut m| m.remove(&id));
            if let Some(entry) = running {
                entry.cancel.cancel();
                let _ = tokio::time::timeout(Duration::from_secs(2), entry.handle).await;
            }
            mgr.scrub_ephemeral(&id);
            let deleted = mgr
                .store
                .delete_download(&id)
                .await
                .map_err(db_to_api_error)?;
            if !deleted {
                return Err(ApiError::not_found(format!("download `{id}` not found")));
            }
            Ok(())
        })
    }

    #[allow(clippy::too_many_lines)]
    fn refresh(
        &self,
        id: String,
        req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            let mut eph = mgr
                .ephemeral
                .lock()
                .ok()
                .and_then(|m| m.get(&id).cloned())
                .unwrap_or(EphemeralJobConfig {
                    headers: BTreeMap::new(),
                    proxy: None,
                    allow_private_network: false,
                    max_conns: None,
                    max_bps: None,
                    explicit_dest_dir: None,
                    explicit_filename: None,
                });
            if !eph.allow_private_network
                && mgr
                    .store
                    .get_setting(&format!("dl_private:{id}"))
                    .await
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some("true")
            {
                eph.allow_private_network = true;
            }

            let _ = validate_request_url(&req.new_url, eph.allow_private_network)
                .map_err(net_to_api_error)?;

            let settings = mgr.current_settings();
            let merged_headers = if req.headers.is_empty() {
                eph.headers.clone()
            } else {
                req.headers.clone()
            };

            let (probe, block0_sample) = mgr
                .transport
                .fetch_refresh_block0(
                    ProbeRequest {
                        url: req.new_url.clone(),
                        referrer_url: req
                            .referrer_url
                            .clone()
                            .or_else(|| detail.referrer_url.clone()),
                        headers: merged_headers.clone(),
                        proxy: eph.proxy.clone(),
                        allow_private_network: eph.allow_private_network,
                        http3_mode: settings.http3_mode,
                    },
                    mgr.shutdown_token.child_token(),
                )
                .await
                .map_err(net_to_api_error)?;

            let saved = SavedDownloadIdentity {
                total_bytes: detail.summary.total_bytes,
                durable_bytes: detail.summary.downloaded_bytes,
                etag: detail.etag.clone(),
                last_modified: detail.last_modified.clone(),
            };
            let remote = RemoteProbeIdentity {
                status_code: if probe.accept_ranges { 206 } else { 200 },
                total_bytes: probe.total_bytes,
                accept_ranges: probe.accept_ranges,
                etag: probe.etag.clone(),
                last_modified: probe.last_modified.clone(),
            };

            let decision = evaluate_smart_refresh(&saved, &remote).map_err(|e| {
                ApiError::conflict(ErrorCode::RefreshIdentityMismatch, e.to_string())
            })?;

            let (verified_by, restart_from_zero) = match decision {
                SmartRefreshDecision::RestartFromZero => {
                    (RefreshVerificationMethod::RestartFromZero, true)
                }
                SmartRefreshDecision::VerifiedByEtag => (RefreshVerificationMethod::Etag, false),
                SmartRefreshDecision::RequireBlock0Sample { .. } => {
                    let (temp_path_opt, stored_cvs) = mgr
                        .store
                        .get_temp_path_and_block_cvs(&id)
                        .await
                        .map_err(db_to_api_error)?;
                    let expected_block0_hash = compute_local_block0_hash(
                        temp_path_opt.as_deref(),
                        &stored_cvs,
                        detail.summary.total_bytes,
                    )
                    .ok_or_else(|| {
                        ApiError::conflict(
                            ErrorCode::RefreshIdentityMismatch,
                            "cannot read local Block 0 to verify refreshed URL identity",
                        )
                    })?;
                    let fetched_block0_hash =
                        compute_sample_block0_hash(&block0_sample, detail.summary.total_bytes);
                    verify_smart_refresh_sample(&expected_block0_hash, &fetched_block0_hash)
                        .map_err(|e| {
                            ApiError::conflict(ErrorCode::RefreshIdentityMismatch, e.to_string())
                        })?;
                    (RefreshVerificationMethod::Block0Blake3, false)
                }
            };

            if restart_from_zero {
                mgr.store
                    .reset_progress_for_restart(&id)
                    .await
                    .map_err(db_to_api_error)?;
            }

            mgr.store
                .update_download_url(&id, &req.new_url, req.referrer_url.as_deref())
                .await
                .map_err(db_to_api_error)?;

            if let Ok(mut map) = mgr.ephemeral.lock() {
                let mut updated = eph;
                updated.headers = merged_headers;
                map.insert(id.clone(), updated);
            }

            mgr.spawn_download_runner(id.clone(), restart_from_zero);

            Ok(RefreshResponse {
                id,
                verified_by,
                state: DownloadState::Probing,
            })
        })
    }

    fn relink(
        &self,
        id: String,
        req: RelinkRequest,
    ) -> BoxFuture<'_, Result<RelinkResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            let path = Path::new(&req.new_path);
            if !path.is_file() {
                return Err(ApiError::bad_request(
                    ErrorCode::InvalidUrl,
                    format!(
                        "relink path does not exist or is not a file: `{}`",
                        req.new_path
                    ),
                ));
            }
            if req.verify_blake3
                && let Some(ref expected) = detail.summary.computed_blake3
            {
                let computed = mgr
                    .verifier
                    .compute_digest(path, ChecksumAlgo::Blake3)
                    .await
                    .map_err(storage_to_api_error)?;
                if !computed.eq_ignore_ascii_case(expected) {
                    return Err(ApiError::conflict(
                        ErrorCode::LocalFileCorrupted,
                        format!("relink BLAKE3 mismatch: expected {expected}, computed {computed}"),
                    ));
                }
            }
            mgr.store
                .relink_file(&id, &req.new_path)
                .await
                .map_err(db_to_api_error)?;
            Ok(RelinkResponse {
                id,
                file_presence: FilePresence::Relocated,
                final_path: req.new_path,
            })
        })
    }

    fn verify(
        &self,
        id: String,
        req: VerifyRequest,
    ) -> BoxFuture<'_, Result<VerifyResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            let final_path = detail.summary.final_path.as_deref().ok_or_else(|| {
                ApiError::conflict(
                    ErrorCode::Conflict,
                    "download does not have a finalized file path yet",
                )
            })?;
            let path = Path::new(final_path);
            if !path.is_file() {
                let _ = mgr.store.refresh_file_presence(&id).await;
                return Err(ApiError::not_found(format!(
                    "file missing on disk: `{final_path}`"
                )));
            }

            let blake3_hex = mgr
                .verifier
                .compute_digest(path, ChecksumAlgo::Blake3)
                .await
                .map_err(storage_to_api_error)?;
            let algo = req.algo.unwrap_or(ChecksumAlgo::Blake3);
            let computed_hex = if algo == ChecksumAlgo::Blake3 {
                blake3_hex.clone()
            } else {
                mgr.verifier
                    .compute_digest(path, algo)
                    .await
                    .map_err(storage_to_api_error)?
            };

            let expected = req.expected_hex.as_deref().or_else(|| {
                if algo == ChecksumAlgo::Blake3 {
                    detail.summary.computed_blake3.as_deref()
                } else {
                    detail
                        .expected_checksum
                        .as_ref()
                        .filter(|c| c.algo == algo)
                        .map(|c| c.hex.as_str())
                }
            });
            let matched = expected.is_none_or(|exp| exp.eq_ignore_ascii_case(&computed_hex));

            Ok(VerifyResponse {
                matched,
                algo,
                computed_hex,
                blake3_hex,
            })
        })
    }

    fn search_history(
        &self,
        query: String,
        presence: Option<FilePresence>,
        limit: u32,
        offset: u32,
    ) -> BoxFuture<'_, Result<SearchResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.store
                .search_history(&query, presence, limit, offset)
                .await
                .map_err(db_to_api_error)
        })
    }

    fn get_settings(&self) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        let view = self.0.current_settings();
        Box::pin(async move { Ok(view) })
    }

    fn update_settings(
        &self,
        patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let updated = {
                let mut g = mgr
                    .settings
                    .write()
                    .map_err(|_| ApiError::internal("settings lock poisoned"))?;
                if let Some(dir) = patch.default_dest_dir {
                    g.default_dest_dir = dir;
                }
                if let Some(v) = patch.max_concurrent_downloads {
                    g.max_concurrent_downloads = v.clamp(1, 16);
                }
                if let Some(v) = patch.default_max_conns_per_download {
                    g.default_max_conns_per_download = v.clamp(1, 16);
                }
                if let Some(v) = patch.write_buffer_mb {
                    g.write_buffer_mb = v.clamp(4, 32);
                }
                if let Some(v) = patch.global_max_bps {
                    g.global_max_bps = v;
                }
                if let Some(v) = patch.http3_mode {
                    g.http3_mode = v;
                }
                if let Some(v) = patch.overwrite_existing {
                    g.overwrite_existing = v;
                }
                if let Some(v) = patch.sqlite_synchronous_full {
                    g.sqlite_synchronous_full = v;
                }
                g.clone()
            };
            let json =
                serde_json::to_string(&updated).map_err(|e| ApiError::internal(e.to_string()))?;
            mgr.store
                .set_setting(SETTINGS_DB_KEY, json)
                .await
                .map_err(db_to_api_error)?;
            debug!("updated daemon global settings");
            Ok(updated)
        })
    }

    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.store.list_rules().await.map_err(db_to_api_error) })
    }

    fn create_rule(
        &self,
        mut rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let id = mgr
                .store
                .insert_rule(rule.clone())
                .await
                .map_err(db_to_api_error)?;
            rule.id = Some(id);
            Ok(rule)
        })
    }

    fn delete_rule(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let deleted = mgr.store.delete_rule(&id).await.map_err(db_to_api_error)?;
            if !deleted {
                return Err(ApiError::not_found(format!("rule `{id}` not found")));
            }
            Ok(())
        })
    }

    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.0.events_tx.subscribe()
    }
}

fn compute_local_block0_hash(
    temp_path: Option<&str>,
    stored_cvs: &[(u64, [u8; 32])],
    total_bytes: Option<u64>,
) -> Option<[u8; 32]> {
    if let Some((_, cv0)) = stored_cvs.iter().find(|(idx, _)| *idx == 0) {
        return Some(*cv0);
    }
    let path = Path::new(temp_path?);
    let file = std::fs::File::open(path).ok()?;
    let read_len = usize::try_from(total_bytes.unwrap_or(BLOCK_SIZE).min(BLOCK_SIZE)).ok()?;
    let mut buf = vec![0u8; read_len];
    let n = dm_platform::read_at_offset(&file, 0, &mut buf).ok()?;
    buf.truncate(n);
    if buf.is_empty() {
        return None;
    }
    Some(compute_sample_block0_hash(&buf, total_bytes))
}

fn compute_sample_block0_hash(sample: &[u8], total_bytes: Option<u64>) -> [u8; 32] {
    if total_bytes.is_some_and(|t| t > BLOCK_SIZE) {
        dm_storage::merkle::hash_block_chaining_value(0, sample)
            .unwrap_or_else(|_| *blake3::hash(sample).as_bytes())
    } else {
        *blake3::hash(sample).as_bytes()
    }
}

fn filename_from_url(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw).ok()?;
    let seg = parsed.path_segments()?.next_back()?;
    if seg.is_empty() {
        None
    } else {
        Some(seg.to_owned())
    }
}

fn current_date_iso() -> String {
    let days = now_epoch_secs() / 86_400;
    let z = i64::try_from(days).unwrap_or(0) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[allow(clippy::needless_pass_by_value)]
fn net_to_api_error(err: NetError) -> ApiError {
    let status = match &err {
        NetError::SsrfBlocked(_) | NetError::InvalidUrl(_) | NetError::InsecureDowngrade => {
            StatusCode::BAD_REQUEST
        }
        NetError::AuthExpired { .. } => StatusCode::UNAUTHORIZED,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError::new(
        status,
        err.to_error_code(),
        err.to_string(),
        err.is_retryable(),
    )
}

#[allow(clippy::needless_pass_by_value)]
fn db_to_api_error(err: DbError) -> ApiError {
    let status = match &err {
        DbError::NotFound(_) => StatusCode::NOT_FOUND,
        DbError::Conflict(_) => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(
        status,
        err.to_error_code(),
        err.to_string(),
        err.is_retryable(),
    )
}

#[allow(clippy::needless_pass_by_value)]
fn storage_to_api_error(err: StorageError) -> ApiError {
    let status = match &err {
        StorageError::Fat32SizeLimit { .. } | StorageError::InsufficientDiskSpace { .. } => {
            StatusCode::BAD_REQUEST
        }
        StorageError::AlreadyExists | StorageError::CorruptedBlock { .. } => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(
        status,
        err.to_error_code(),
        err.to_string(),
        err.is_retryable(),
    )
}

#[allow(dead_code, clippy::needless_pass_by_value)]
fn core_to_api_error(err: CoreError) -> ApiError {
    let status = match &err {
        CoreError::InvalidUrl(_) | CoreError::InvalidPath(_) => StatusCode::BAD_REQUEST,
        CoreError::InvalidTransition { .. }
        | CoreError::RemoteFileChanged(_)
        | CoreError::RefreshIdentityMismatch(_)
        | CoreError::LocalFileCorrupted(_)
        | CoreError::ChecksumMismatch { .. } => StatusCode::CONFLICT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    ApiError::new(
        status,
        err.to_error_code(),
        err.to_string(),
        err.is_retryable(),
    )
}
