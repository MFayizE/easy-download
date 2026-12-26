use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dm_core::error::{CoreError, DbError, NetError, StorageError};
use dm_core::refresh::{
    RemoteProbeIdentity, ResumeDecision, SavedDownloadIdentity, SmartRefreshDecision,
    evaluate_smart_refresh, validate_resume_probe, verify_smart_refresh_sample,
};
use dm_core::router::RuleRouter;
use dm_core::sanitize::{SafeDestPath, resolve_safe_dest};
use dm_core::scheduler::{
    AdaptiveController, BLOCK_SIZE, HEDGE_MAX_REM_BYTES, HEDGE_SPEED_RATIO, HEDGE_STALL_MS,
    SchedulerAction, SegmentPlan,
};
use dm_core::traits::{
    FileAllocationSpec, IntegrityVerifier as _, MetadataStore as _, OriginInfo, ProbeRequest,
    RangeRequest, RouteInput, SegmentCheckpoint, SmartRouter as _, StorageBackend as _,
};
use dm_db::{EnqueueKeyClaim, NewDownloadRecord, ProbeMetadataUpdate, SqliteStore};
use dm_ipc::{ApiError, BoxFuture, DaemonService, FileRemoval, RemoteKeyRecord};
use dm_net::meter::{Connections, Work};
use dm_net::{AllowedHosts, SecureHttpTransport, TransferMeter, validate_request_url};
use dm_protocol::v1::{
    CancelRequest, ChecksumAlgo, DownloadDetail, DownloadEvent, DownloadProgressItem,
    DownloadState, DownloadStatsResponse, EnqueueRequest, EnqueueResponse, FilePresence,
    HealthResponse, Http3Mode, LinePlace, ListDownloadsResponse, ListFilter, PriorityMode,
    ProtocolKind, ProxySpec, RefreshRequest, RefreshResponse, RefreshVerificationMethod,
    RelinkRequest, RelinkResponse, ResumeRequest, RoutingRuleSpec, RuleTestRequest,
    RuleTestResponse, ScheduleConfig, SearchResponse, SegmentProgress, SettingsPatch, SettingsView,
    ShutdownRequest, VerifyRequest, VerifyResponse,
};
use dm_protocol::{ErrorCode, Redacted};
use dm_storage::integrity::LocalIntegrityVerifier;
use dm_storage::storage::CoalescedPositionedStorage;
use http::StatusCode;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::governor::BandwidthGovernor;
use crate::metered::MeteredPolicy;
use crate::postproc_api::DaemonPostProc;
use dm_protocols::site_login::LoginBook;

use crate::protocols_api::{
    DaemonProtocols, JobAccess, ProtocolFailure, ProtocolOutcome, apply_resolved_cloud_target,
    validate_direct_transfer_url,
};
use crate::resume::{self, ResumeDescriptor, ResumeKind};

mod after_download;
mod again;
mod awake;
mod convert;
mod handoff;
mod place;
mod policies;
pub use awake::spawn_awake_watcher;
pub use policies::spawn_speed_governor;
pub use queues::spawn_queue_clock;
pub use removal::MoveToTrash;
pub use watching::spawn_watcher;
mod queue;
mod queues;
mod removal;
mod restart;
mod speeds;
mod streams;
mod target;
mod torrents;
mod unpacking;
mod watching;
use speeds::Speeds;

const SETTINGS_DB_KEY: &str = "global_settings_v1";
const SCHEDULE_DB_KEY: &str = "schedule_config_v1";
/// Settings-table key prefix of the request behind a `yt-dlp` download, to run it again.
const MEDIA_DB_KEY: &str = "dl_media";
/// Periodic checkpoint byte threshold (`16 MiB`, within locked `<= 8–16 MiB` rollback SLO).
const CHECKPOINT_BYTES_THRESHOLD: u64 = 16 * 1024 * 1024;
/// Periodic checkpoint time threshold (`2 s`).
const CHECKPOINT_TIME_INTERVAL: Duration = Duration::from_secs(2);
/// Live telemetry sampling tick (`500 ms`).
const TELEMETRY_TICK_INTERVAL: Duration = Duration::from_millis(500);
/// Live adaptive epoch evaluation interval (`2.0 s`).
const EPOCH_EVAL_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum retries on `429`/`503` rate-limit storms before failing cleanly.
const MAX_RATE_LIMIT_RETRIES: u8 = 6;
/// Bit flag mixed into writer coalescer IDs for speculative hedged workers so
/// primary and hedged streams never interleave inside the same coalescer buffer.
const HEDGE_COALESCER_FLAG: u32 = 0x8000_0000;
/// Bounded event broadcast capacity (`256` frames).
const EVENT_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug)]
enum WorkerError {
    Net(NetError),
    Storage(StorageError),
}

impl From<NetError> for WorkerError {
    fn from(err: NetError) -> Self {
        Self::Net(err)
    }
}

impl From<StorageError> for WorkerError {
    fn from(err: StorageError) -> Self {
        Self::Storage(err)
    }
}

fn host_port_key(raw_url: &str) -> Option<String> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Some(format!("{host}:{port}"))
}

/// Ephemeral, memory-only per-download runtime metadata (never written to SQLite).
#[derive(Clone)]
struct EphemeralJobConfig {
    headers: BTreeMap<String, Redacted<String>>,
    proxy: Option<ProxySpec>,
    allow_private_network: bool,
    max_conns: Option<u8>,
    explicit_dest_dir: Option<PathBuf>,
    explicit_filename: Option<String>,
    /// Also stored under [`HOSTS_KEY`], so that a restart keeps it.
    allowed_hosts: Option<AllowedHosts>,
}

/// Settings key prefix of a job's host list (JSON).
const HOSTS_KEY: &str = "dl_hosts";
/// Settings key prefix of the folder that a download stays in.
const FOLDER_KEY: &str = "dl_dest";
/// Settings key prefix of the name that the user gave a download.
const NAME_KEY: &str = "dl_name";

/// Every settings-table key prefix that holds data of one download (`prefix:id`). The rows go with
/// the download; the resume descriptor has its own cleanup in [`crate::resume`].
const DOWNLOAD_KEYS: &[&str] = &[
    FOLDER_KEY,
    "dl_private",
    "dl_motw",
    "dl_proto",
    HOSTS_KEY,
    NAME_KEY,
    place::PLACE_KEY,
    MEDIA_DB_KEY,
    again::REQUEST_KEY,
    removal::FILES_KEY,
    streams::DESCRIPTOR_KEY,
    handoff::VAULT_JOB_KEY,
    handoff::HANDOFF_KEY,
    after_download::OVERFLOW_KEY,
    after_download::SIGNATURE_KEY,
    after_download::POSTPROC_KEY,
];

/// The settings of a new installation.
fn first_settings(default_dest_dir: String) -> SettingsView {
    SettingsView {
        default_dest_dir,
        max_concurrent_downloads: 4,
        default_max_conns_per_download: 8,
        write_buffer_mb: 16,
        global_max_bps: None,
        http3_mode: Http3Mode::Auto,
        overwrite_existing: false,
        sqlite_synchronous_full: false,
        pause_on_metered: false,
        overflow_dir: None,
        queues: Vec::new(),
        watch_dir: None,
        keep_awake: true,
    }
}

/// Paths of one download, checked by [`DownloadManager::deletable_files`].
struct DeletableFiles {
    dest_dir: String,
    filename: String,
    final_path: Option<String>,
    /// The files beside the one at `final_path`.
    others: Vec<String>,
    temp_path: Option<String>,
}

struct RunningTaskEntry {
    cancel: CancellationToken,
    pause_requested: Arc<std::sync::atomic::AtomicBool>,
    /// The user has chosen a place for the file. Only [`DownloadManager::follow_place`] listens.
    place_chosen: Arc<tokio::sync::Notify>,
    handle: JoinHandle<()>,
}

/// Core `downdeck-daemon` orchestrator composing `dm-core`, `dm-net`, `dm-storage`,
/// and `dm-db`, implementing [`DaemonService`] for local IPC.
pub struct DownloadManager {
    store: Arc<SqliteStore>,
    transport: Arc<SecureHttpTransport>,
    storage: Arc<CoalescedPositionedStorage>,
    verifier: LocalIntegrityVerifier,
    events_tx: broadcast::Sender<DownloadEvent>,
    settings: RwLock<SettingsView>,
    governor: Mutex<BandwidthGovernor>,
    ephemeral: Mutex<HashMap<String, EphemeralJobConfig>>,
    /// Makes a job's URL and its request config (headers, private-network opt-in) one unit:
    /// [`Self::commit_refresh`] writes both and [`Self::job_snapshot`] reads both under it.
    refresh_lock: tokio::sync::Mutex<()>,
    running: Mutex<HashMap<String, RunningTaskEntry>>,
    /// Downloads that a shutdown stopped before [`Self::drain_for_shutdown`] took over `running`.
    stopped_early: Mutex<Vec<String>>,
    pending_queue: Mutex<VecDeque<queue::Waiting>>,
    queues: queues::Queues,
    /// What to do with archives when they are complete.
    plans: unpacking::Plans,
    /// The user chose another watch folder.
    watch_wake: tokio::sync::Notify,
    awake_wake: tokio::sync::Notify,
    program: restart::Program,
    /// Failed tries of downloads that wait after a network failure.
    tries: Mutex<HashMap<String, queue::Tries>>,
    /// Makes choosing a partial file and storing the choice one unit.
    target_lock: tokio::sync::Mutex<()>,
    shutdown_token: CancellationToken,
    started_at: Instant,
    portable: bool,
    progress_seq: Arc<AtomicU64>,
    speeds: Speeds,
    active_protocols: Arc<Mutex<HashMap<String, ProtocolKind>>>,
    pub postproc: Arc<DaemonPostProc>,
    pub protocols: Arc<DaemonProtocols>,
    logins: Arc<LoginBook>,
    /// What each running transfer measures about itself.
    meters: Mutex<HashMap<String, Arc<TransferMeter>>>,
    /// Tells the speed governor that a transfer started or a limit changed.
    speed_wake: tokio::sync::Notify,
    metered: MeteredPolicy,
    /// Orders the writes of the list in `metered`.
    metered_save: tokio::sync::Mutex<()>,
    /// Makes looking up an idempotency key and inserting its download one unit.
    enqueue_key_lock: tokio::sync::Mutex<()>,
    /// Makes a saved remote and its key in the credential store one unit.
    remotes_lock: tokio::sync::Mutex<()>,
    /// The app folder; the receipt key lives in it.
    data_dir: PathBuf,
    /// Makes creating the receipt key one unit.
    receipt_key_lock: tokio::sync::Mutex<()>,
    /// Checks and actions after a download, by download.
    actions: Mutex<HashMap<String, after_download::ActionTask>>,
    place_locks: place::PlaceLocks,
    /// Partial files that running downloads are being moved to. The database does not name them
    /// yet, and no other download may take them.
    moving_to: Mutex<HashMap<String, PathBuf>>,
    action_turns: tokio::sync::Semaphore,
    /// `true` only under `--insecure-allow-plaintext-remote` (reported by `/v1/health`).
    remote_insecure: AtomicBool,
    /// Takes the place of the recycle bin of the system.
    trash: std::sync::OnceLock<MoveToTrash>,
    shares: torrents::Shares,
    /// WASM plugin registry + sandbox supervisor (feature `plugins`; unset = unavailable).
    #[cfg(feature = "plugins")]
    plugins: std::sync::OnceLock<crate::plugins_api::PluginService>,
}

impl DownloadManager {
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        store: Arc<SqliteStore>,
        transport: Arc<SecureHttpTransport>,
        storage: Arc<CoalescedPositionedStorage>,
        default_dest_dir: PathBuf,
        sidecars_dir: PathBuf,
        config_dir: PathBuf,
        portable: bool,
        shutdown_token: CancellationToken,
    ) -> Self {
        let default_settings = first_settings(default_dest_dir.to_string_lossy().into_owned());

        // `<data>/downloads`, next to `<data>/sidecars`.
        let private_downloads_dir = sidecars_dir.with_file_name("downloads");
        let mut loaded_settings = match store.get_setting(SETTINGS_DB_KEY).await {
            Ok(Some(json)) => {
                serde_json::from_str::<SettingsView>(&json).unwrap_or(default_settings)
            }
            _ => default_settings,
        };
        // Older versions stored their own hidden folder together with any other setting.
        if Path::new(&loaded_settings.default_dest_dir) == private_downloads_dir {
            loaded_settings.default_dest_dir = default_dest_dir.to_string_lossy().into_owned();
        }
        let loaded_schedule = match store.get_setting(SCHEDULE_DB_KEY).await {
            Ok(Some(json)) => serde_json::from_str::<ScheduleConfig>(&json).unwrap_or_default(),
            _ => ScheduleConfig::default(),
        };

        // `<data>/resume` sits next to `<data>/sidecars` (both under the app root directory).
        let data_dir = sidecars_dir
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let resume_dir = data_dir.join("resume");
        let postproc = Arc::new(
            DaemonPostProc::new(&store, Arc::clone(&transport), sidecars_dir, portable).await,
        );
        let logins = Arc::new(LoginBook::new(postproc.find_login()));
        transport.set_logins(logins.clone());
        let protocols = Arc::new(
            DaemonProtocols::new(
                &store,
                Arc::clone(&transport),
                &config_dir,
                default_dest_dir,
                portable,
                resume_dir,
                Arc::clone(&postproc.processor.vault),
                postproc.find_login(),
            )
            .await,
        );
        let metered = Self::load_metered_policy(&store).await;
        if let Err(err) = store.interrupt_unfinished_postproc().await {
            warn!(error = %err, "failed marking interrupted post-download actions");
        }
        let queues = queues::Queues::load(&store, loaded_settings.queues.clone()).await;
        let plans = unpacking::Plans::load(&store).await;
        let shares = torrents::Shares::load(&store).await;
        let (events_tx, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let manager = Self {
            store,
            transport,
            storage,
            verifier: LocalIntegrityVerifier,
            events_tx,
            settings: RwLock::new(loaded_settings),
            governor: Mutex::new(BandwidthGovernor::new(loaded_schedule)),
            ephemeral: Mutex::new(HashMap::new()),
            refresh_lock: tokio::sync::Mutex::new(()),
            running: Mutex::new(HashMap::new()),
            stopped_early: Mutex::new(Vec::new()),
            pending_queue: Mutex::new(VecDeque::new()),
            queues,
            plans,
            watch_wake: tokio::sync::Notify::new(),
            awake_wake: tokio::sync::Notify::new(),
            program: restart::Program::running(),
            tries: Mutex::new(HashMap::new()),
            target_lock: tokio::sync::Mutex::new(()),
            shutdown_token,
            started_at: Instant::now(),
            portable,
            progress_seq: Arc::new(AtomicU64::new(1)),
            speeds: Speeds::default(),
            active_protocols: Arc::new(Mutex::new(HashMap::new())),
            postproc,
            protocols,
            logins,
            meters: Mutex::new(HashMap::new()),
            speed_wake: tokio::sync::Notify::new(),
            metered,
            metered_save: tokio::sync::Mutex::new(()),
            enqueue_key_lock: tokio::sync::Mutex::new(()),
            remotes_lock: tokio::sync::Mutex::new(()),
            data_dir,
            receipt_key_lock: tokio::sync::Mutex::new(()),
            actions: Mutex::new(HashMap::new()),
            place_locks: place::PlaceLocks::default(),
            moving_to: Mutex::new(HashMap::new()),
            action_turns: tokio::sync::Semaphore::new(after_download::PARALLEL_ACTIONS),
            remote_insecure: AtomicBool::new(false),
            trash: std::sync::OnceLock::new(),
            shares,
            #[cfg(feature = "plugins")]
            plugins: std::sync::OnceLock::new(),
        };
        manager.sweep_stream_staging().await;
        manager.refresh_speed_limit();
        manager
    }

    /// The daemon was started with options that only its starter knows.
    pub fn set_started_by_hand(&self) {
        self.program.set_started_by_hand();
    }

    /// Marks the daemon as serving a plaintext remote listener (`/v1/health` `insecure: true`).
    pub fn set_remote_insecure(&self, insecure: bool) {
        self.remote_insecure.store(insecure, Ordering::SeqCst);
    }

    /// The last step of a running download. One that the shutdown has stopped before
    /// [`Self::drain_for_shutdown`] could look is remembered for it.
    fn leave_registry(&self, id: &str) {
        let Ok(mut running) = self.running.lock() else {
            return;
        };
        let left = running.remove(id).is_some();
        // Its queue can have ended the run a second time while it was ending. A mark that stays
        // would hide the next run from its queue.
        self.queues.release(id);
        if left
            && self.shutdown_token.is_cancelled()
            && let Ok(mut stopped) = self.stopped_early.lock()
        {
            stopped.push(id.to_owned());
        }
    }

    /// What was read from the vault before does not count any more.
    async fn secrets_changed(&self) -> Result<(), ApiError> {
        self.logins.forget_all();
        self.protocols.apply_settings_again()?;
        self.postproc.save_labels(&self.store).await
    }

    async fn finish_protocol_job(
        self: &Arc<Self>,
        id: &str,
        outcome: ProtocolOutcome,
        cancel: &CancellationToken,
        pause_requested: &AtomicBool,
    ) {
        self.count_uploads(id).await;
        match outcome {
            Ok(done) => {
                if let Err(err) = self.store.mark_finalizing(id, &done.hash_hex).await {
                    warn!(download_id = %id, error = %err, "failed marking protocol download Finalizing");
                }
                self.record_other_files(id, &done.other_files).await;
                let place_lock = self.place_locks.lock(id).await;
                if let Err(err) = self
                    .store
                    .mark_completed(id, &done.final_path, done.total_bytes, &done.hash_hex)
                    .await
                {
                    warn!(download_id = %id, error = %err, "failed committing Completed row");
                    return;
                }
                let final_path = self.settle_place(id, done.final_path).await;
                drop(place_lock);
                self.end_protocol(id).await;
                self.torrent_is_complete(id, done.total_bytes).await;
                self.emit_state_change(id, DownloadState::Running, DownloadState::Completed);
                self.emit(DownloadEvent::Completed {
                    id: id.to_owned(),
                    final_path,
                    total_bytes: done.total_bytes,
                    blake3_hex: done.hash_hex,
                });
                self.start_sharing(id);
            }
            Err(ProtocolFailure {
                code,
                message,
                retry,
            }) => {
                let here = self.meter(id).position();
                if here > 0 {
                    let _ = self.store.record_progress(id, here, None).await;
                }
                if cancel.is_cancelled() {
                    // Stopped from outside (pause / kill-switch / shutdown / cancel / delete).
                    // `pause_requested` => this task owns the `Paused` row; otherwise the
                    // `cancel`/`delete` handler persists the terminal state itself.
                    if pause_requested.load(Ordering::SeqCst)
                        && self
                            .store
                            .update_state(id, DownloadState::Paused, false, None, None)
                            .await
                            .is_ok()
                    {
                        self.emit_state_change(id, DownloadState::Running, DownloadState::Paused);
                    }
                } else if code == ErrorCode::VpnKillSwitchTriggered {
                    // Fail-closed kill-switch hit from inside the job (before the 1 s watcher):
                    // park the transfer as Paused so it resumes once the interface is back.
                    if self
                        .store
                        .update_state(
                            id,
                            DownloadState::Paused,
                            false,
                            Some(code),
                            Some(message.clone()),
                        )
                        .await
                        .is_ok()
                    {
                        self.emit_state_change(id, DownloadState::Running, DownloadState::Paused);
                        let _ = self.events_tx.send(DownloadEvent::DownloadFailed {
                            id: id.to_owned(),
                            code,
                            message,
                            retryable: true,
                        });
                    }
                } else if retry {
                    let failure = queue::NetworkFailure {
                        code,
                        message,
                        known_server: here > 0,
                        from_zero: false,
                        downloaded_bytes: here,
                        retry_after: None,
                    };
                    self.try_again_later(id, DownloadState::Running, failure, cancel)
                        .await;
                } else {
                    self.fail_download(id, DownloadState::Running, code, message, false)
                        .await;
                }
            }
        }
    }

    /// After the last run of a non-HTTP download, its descriptor and manifest are not needed. Those
    /// of a torrent stay with its row, to share it or to load it again.
    async fn end_protocol(&self, id: &str) {
        let scheme = self.store.get_download_scheme(id).await.ok().flatten();
        if scheme.as_deref().and_then(ResumeKind::from_scheme) == Some(ResumeKind::Torrent) {
            self.protocols.forget_peer_snapshot(id);
        } else {
            self.protocols.scrub_resume(&self.store, id).await;
        }
    }

    /// Cancels/pauses every active download when the VPN kill-switch trips.
    pub fn pause_active_for_kill_switch(&self, reason: &str) {
        self.interrupt_sharing();
        let entries: Vec<(String, CancellationToken, Arc<AtomicBool>)> = self
            .running
            .lock()
            .ok()
            .map(|guard| {
                guard
                    .iter()
                    .map(|(id, e)| (id.clone(), e.cancel.clone(), Arc::clone(&e.pause_requested)))
                    .collect()
            })
            .unwrap_or_default();
        for (id, cancel, pause_req) in entries {
            pause_req.store(true, Ordering::SeqCst);
            cancel.cancel();
            let _ = self.events_tx.send(DownloadEvent::DownloadFailed {
                id,
                code: ErrorCode::VpnKillSwitchTriggered,
                message: reason.to_owned(),
                retryable: false,
            });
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
        let mut stopped: Vec<String> = entries.iter().map(|(id, _)| id.clone()).collect();
        // After `running` was emptied: whoever is not in one of the two is in the other.
        if let Ok(mut early) = self.stopped_early.lock() {
            stopped.append(&mut early);
        }

        let _ = tokio::time::timeout(timeout, async {
            for (_, entry) in entries {
                let _ = entry.handle.await;
            }
            // A download that just completed may have started its actions.
            for actions in self.stop_all_actions() {
                let _ = actions.await;
            }
            for sharing in self.leave_sharing() {
                let _ = sharing.await;
            }
        })
        .await;
        self.note_interrupted(&stopped).await;

        if let Ok(mut eph) = self.ephemeral.lock() {
            eph.clear();
        }

        if let Err(err) = self.store.shutdown().await {
            warn!(error = %err, "SQLite WAL truncate shutdown returned error");
        }
    }

    fn current_settings(&self) -> SettingsView {
        self.settings
            .read()
            .map_or_else(|_| first_settings(".".to_owned()), |g| g.clone())
    }

    fn emit(&self, event: DownloadEvent) {
        #[cfg(feature = "plugins")]
        self.spawn_post_hooks(&event);
        let _ = self.events_tx.send(event);
    }

    /// Attaches the plugin service (once, at daemon startup).
    #[cfg(feature = "plugins")]
    pub fn set_plugins(&self, service: crate::plugins_api::PluginService) {
        let _ = self.plugins.set(service);
    }

    /// Runs enabled `post_hook` plugins for a finished download on a detached task, so a slow or
    /// hostile plugin can never delay or fail the download itself.
    #[cfg(feature = "plugins")]
    fn spawn_post_hooks(&self, event: &DownloadEvent) {
        let DownloadEvent::Completed {
            id,
            final_path,
            total_bytes,
            blake3_hex,
        } = event
        else {
            return;
        };
        let Some(service) = self.plugins.get().cloned() else {
            return;
        };
        let store = Arc::clone(&self.store);
        let id = id.clone();
        let filename = std::path::Path::new(final_path.as_str())
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (total_bytes, blake3) = (*total_bytes, blake3_hex.clone());
        tokio::spawn(async move {
            let detail = store.get_download(&id).await.ok();
            let meta = completed_metadata(detail.as_ref(), filename, total_bytes, blake3);
            service.run_post_hooks(&meta).await;
        });
    }

    fn emit_state_change(&self, id: &str, from: DownloadState, to: DownloadState) {
        if from != to {
            info!(download_id = %id, ?from, ?to, "state");
        }
        self.emit(DownloadEvent::StateChanged {
            id: id.to_owned(),
            from,
            to,
            ts_ms: now_epoch_ms(),
        });
    }

    /// Reads a job's row together with the request config that belongs to its current URL.
    async fn job_snapshot(
        &self,
        id: &str,
    ) -> Result<(DownloadDetail, EphemeralJobConfig), DbError> {
        let _unit = self.refresh_lock.lock().await;
        let detail = self.store.get_download(id).await?;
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
                explicit_dest_dir: None,
                explicit_filename: None,
                allowed_hosts: None,
            });
        if eph.allowed_hosts.is_none()
            && let Some(stored) = self.store.get_setting(&format!("{HOSTS_KEY}:{id}")).await?
        {
            // A damaged entry must not lift the limit.
            let hosts = serde_json::from_str::<Vec<String>>(&stored)
                .ok()
                .and_then(|hosts| AllowedHosts::new(&hosts).ok())
                .unwrap_or_else(AllowedHosts::none);
            eph.allowed_hosts = Some(hosts);
        }
        if eph.explicit_filename.is_none() {
            eph.explicit_filename = self.store.get_setting(&format!("{NAME_KEY}:{id}")).await?;
        }
        if !eph.allow_private_network {
            eph.allow_private_network = self
                .store
                .get_setting(&format!("dl_private:{id}"))
                .await
                .ok()
                .flatten()
                .as_deref()
                == Some("true");
        }
        Ok((detail, eph))
    }

    /// The transport for this job's requests. It refuses hosts outside the job's list.
    fn job_transport(&self, config: &EphemeralJobConfig) -> Arc<SecureHttpTransport> {
        config.allowed_hosts.clone().map_or_else(
            || Arc::clone(&self.transport),
            |hosts| Arc::new(self.transport.confined_to(hosts)),
        )
    }

    /// Points a job at a new URL and replaces its request config. `settings` are the persisted
    /// per-job values that belong to the new config.
    async fn commit_refresh(
        &self,
        id: &str,
        new_url: &str,
        referrer: Option<&str>,
        config: EphemeralJobConfig,
        settings: Vec<(String, String)>,
    ) -> Result<(), DbError> {
        let _unit = self.refresh_lock.lock().await;
        for (key, value) in settings {
            self.store.set_setting(&key, value).await?;
        }
        let previous = self
            .ephemeral
            .lock()
            .ok()
            .and_then(|mut map| map.insert(id.to_owned(), config));
        let updated = self.store.update_download_url(id, new_url, referrer).await;
        if updated.is_err()
            && let Ok(mut map) = self.ephemeral.lock()
        {
            // The row still has the old URL, so it keeps the old config.
            match previous {
                Some(old) => map.insert(id.to_owned(), old),
                None => map.remove(id),
            };
        }
        updated
    }

    /// The files of a download that the current caller may delete, `None` when a remote caller
    /// asks and one of them lies outside the jail. Callers delete exactly these paths: a row read
    /// again later may name others.
    async fn deletable_files(&self, id: &str) -> Result<Option<DeletableFiles>, ApiError> {
        let detail = self.store.get_download(id).await.map_err(db_to_api_error)?;
        let (temp_path, _) = self
            .store
            .get_temp_path_and_block_cvs(id)
            .await
            .map_err(db_to_api_error)?;
        // Until it completes, the final path is only a plan: a file there is someone else's.
        let owned = detail.summary.state == DownloadState::Completed
            || self.failed_after_completion(id).await;
        let final_path = detail.summary.final_path.filter(|_| owned);
        let others = if owned {
            self.other_files(id).await
        } else {
            Vec::new()
        };
        let files = DeletableFiles {
            dest_dir: detail.summary.dest_dir,
            filename: detail.summary.filename,
            final_path,
            others,
            temp_path,
        };
        // Staged partials are removed from the folder even without a final path.
        let allowed = [
            Some(&files.dest_dir),
            files.final_path.as_ref(),
            files.temp_path.as_ref(),
        ]
        .into_iter()
        .flatten()
        .chain(&files.others)
        .all(|p| dm_ipc::caller::jail_stored_path(Path::new(p)).is_ok());
        Ok(allowed.then_some(files))
    }

    /// Ends the run of a download and takes it out of the line. Waits for the end, but not longer
    /// than `limit`; a run that is still busy then, for example with a slow disk, is returned.
    async fn stop_run(&self, id: &str, limit: Duration) -> Option<JoinHandle<()>> {
        self.remove_from_queue(id);
        let entry = self.running.lock().ok().and_then(|mut m| m.remove(id))?;
        entry.cancel.cancel();
        let mut run = entry.handle;
        let ended = tokio::time::timeout(limit, &mut run).await.is_ok();
        // Again: the run that just ended may have put it in the line after a network failure.
        self.remove_from_queue(id);
        (!ended).then_some(run)
    }

    fn scrub_ephemeral(&self, id: &str) {
        self.speeds.forget(id);
        if let Ok(mut guard) = self.ephemeral.lock() {
            guard.remove(id);
        }
    }

    /// Removes every settings row of one download ([`DOWNLOAD_KEYS`]).
    async fn delete_download_settings(&self, id: &str) {
        for key in DOWNLOAD_KEYS {
            let _ = self.store.delete_setting(&format!("{key}:{id}")).await;
        }
        self.queues.forget(id, &self.store).await;
        self.plans.take(id, &self.store).await;
        self.forget_share(id).await;
    }

    fn start_runner_now(self: &Arc<Self>, id: String, restart_from_zero: bool) {
        if let Ok(mut registry) = self.running.lock() {
            self.start_registered(&mut registry, id, restart_from_zero);
        }
    }

    /// Starts a run while the caller holds the registry. A caller that has looked for a place holds
    /// it from there on, so that neither the places nor the queue of `id` change in between.
    fn start_registered(
        self: &Arc<Self>,
        registry: &mut HashMap<String, RunningTaskEntry>,
        id: String,
        restart_from_zero: bool,
    ) {
        let cancel = self.shutdown_token.child_token();
        let pause_requested = Arc::new(AtomicBool::new(false));
        let mgr = Arc::clone(self);
        let id_clone = id.clone();
        let cancel_clone = cancel.clone();
        let pause_clone = Arc::clone(&pause_requested);

        // The registry stays locked across spawn + insert: the task removes its own entry and must
        // not do so before the entry exists.
        if registry.contains_key(&id) {
            return;
        }
        self.transfer_starts(&id);
        let handle = tokio::spawn(async move {
            Box::pin(Arc::clone(&mgr).run_download_lifecycle(
                &id_clone,
                restart_from_zero,
                cancel_clone,
                pause_clone,
            ))
            .await;
            mgr.back_in_line(&id_clone).await;
            mgr.leave_registry(&id_clone);
            mgr.transfer_ended(&id_clone);
            mgr.drain_queue();
        });
        registry.insert(
            id,
            RunningTaskEntry {
                cancel,
                pause_requested,
                place_chosen: Arc::default(),
                handle,
            },
        );
    }

    /// Best-effort removal of the staged `.ddpart` data of a non-HTTP download (called before its
    /// descriptor is scrubbed, when the user asked to delete partial data).
    async fn remove_staged_partials(&self, id: &str, dest_dir: &str, filename: &str) {
        let Ok((desc, payload)) = resume::load(&self.store, self.protocols.resume_dir(), id).await
        else {
            return;
        };
        let target_dir = PathBuf::from(dest_dir);
        let mut victims: Vec<PathBuf> = Vec::new();
        let ddpart = |name: &str| {
            let mut p = target_dir.join(name).into_os_string();
            p.push(".");
            p.push(dm_protocol::PARTIAL_FILE_EXTENSION);
            PathBuf::from(p)
        };
        let simple = |n: &str| !n.is_empty() && !n.contains(['/', '\\']) && n != "." && n != "..";
        match (desc.kind, payload) {
            (ResumeKind::Metalink, Some(bytes)) => {
                if let Ok(doc) = dm_protocols::metalink::parse_metalink(&bytes) {
                    for f in &doc.files {
                        if simple(&f.name) {
                            victims.push(ddpart(&f.name));
                        }
                    }
                }
            }
            (ResumeKind::Torrent, Some(bytes)) => {
                if let Ok(meta) = dm_protocols::torrent::parse_torrent_bytes(&bytes)
                    && let Ok(layout) = dm_protocols::torrent::build_layout(
                        &meta,
                        &target_dir,
                        desc.selected_files.as_deref(),
                    )
                {
                    victims.extend(layout.files.iter().map(|f| f.partial_path.clone()));
                    victims.push(layout.pad_path.clone());
                }
            }
            (ResumeKind::Sftp | ResumeKind::Ftps | ResumeKind::Ftp, _) if simple(filename) => {
                victims.push(ddpart(filename));
            }
            _ => {}
        }
        for v in victims {
            let _ = std::fs::remove_file(v);
        }
    }

    /// Resumes a Metalink / BitTorrent / SFTP / FTPS / FTP download from its persisted
    /// descriptor inside the already-registered runner slot (so queueing, pause, cancel, delete,
    /// kill-switch and shutdown behave exactly like a fresh protocol job).
    ///
    /// Credentials are fetched from the `SecretVault` only when the job body runs. A missing or
    /// corrupt descriptor / payload fails the row with `INTERNAL_ERROR` instead of panicking.
    async fn run_protocol_resume(
        self: &Arc<Self>,
        id: &str,
        prev_state: DownloadState,
        original_url: &str,
        restart_from_zero: bool,
        cancel: &CancellationToken,
        pause_requested: &AtomicBool,
    ) {
        let loaded = resume::load(&self.store, self.protocols.resume_dir(), id).await;
        let (desc, payload) = match loaded {
            Ok(v) => v,
            Err(err) => {
                self.fail_download(
                    id,
                    prev_state,
                    ErrorCode::InternalError,
                    format!("cannot resume: {err}"),
                    false,
                )
                .await;
                return;
            }
        };
        let job = match payload {
            Some(link) if desc.is_magnet => Ok(self.magnet_job(id, desc, link, restart_from_zero)),
            payload => self.protocols.job_from_descriptor(
                id,
                &desc,
                payload.as_deref(),
                original_url,
                &self.torrent_run(id, restart_from_zero),
            ),
        };
        let job = match job {
            Ok(job) => job,
            Err(failure) => {
                self.fail_download(id, prev_state, failure.code, failure.message, false)
                    .await;
                return;
            }
        };
        if let Err(err) = self
            .store
            .update_state(id, DownloadState::Running, true, None, None)
            .await
        {
            warn!(download_id = %id, error = %err, "failed transitioning protocol download to Running");
            return;
        }
        self.emit_state_change(id, prev_state, DownloadState::Running);
        let outcome = job(self.job_access(id, cancel)).await;
        self.finish_protocol_job(id, outcome, cancel, pause_requested)
            .await;
    }

    /// What a non-HTTP transfer gets: the speed limits that count for it, and a way to say how far
    /// it is.
    fn job_access(&self, id: &str, cancel: &CancellationToken) -> JobAccess {
        let meter = self.meter(id);
        let reporter = self.reporter(id, 0);
        let store = Arc::clone(&self.store);
        let owned = id.to_owned();
        let seen = Mutex::new(None::<(u64, Option<u64>)>);
        JobAccess {
            cancel: cancel.clone(),
            pacer: self.pacer_for(id),
            progress: Arc::new(move |done, total| {
                let before = seen.lock().ok().and_then(|mut s| s.replace((done, total)));
                meter.set_position(done);
                let Some((last, known)) = before else {
                    // What is here already does not count for the speed.
                    reporter.begin(done);
                    if total.is_some() {
                        let (store, id) = (Arc::clone(&store), owned.clone());
                        tokio::spawn(async move { store.record_progress(&id, done, total).await });
                    }
                    return;
                };
                meter.record(dm_net::meter::Work {
                    bytes: done.saturating_sub(last),
                    ..dm_net::meter::Work::default()
                });
                reporter.send(done, total.or(known), 1, false);
            }),
            changed: {
                let (events, id) = (self.events_tx.clone(), id.to_owned());
                Arc::new(move || {
                    let _ = events.send(DownloadEvent::StateChanged {
                        id: id.clone(),
                        from: DownloadState::Running,
                        to: DownloadState::Running,
                        ts_ms: now_epoch_ms(),
                    });
                })
            },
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
        let Ok((detail, eph)) = self.job_snapshot(id).await else {
            return;
        };
        let scheme = self.store.get_download_scheme(id).await.ok().flatten();
        if scheme.as_deref() == Some(streams::STREAM_SCHEME) {
            Box::pin(self.run_stream_job(id, eph, restart_from_zero, &cancel, &pause_requested))
                .await;
            return;
        }
        info!(download_id = %id, url = %detail.summary.original_url, "download starts");
        if let Some(scheme) = scheme
            && ResumeKind::from_scheme(&scheme).is_some()
        {
            self.run_protocol_resume(
                id,
                detail.summary.state,
                &detail.summary.original_url,
                restart_from_zero,
                &cancel,
                &pause_requested,
            )
            .await;
            return;
        }
        if let Ok(Some(request)) = self
            .store
            .get_setting(&format!("{MEDIA_DB_KEY}:{id}"))
            .await
        {
            self.run_media_job(
                id,
                detail.summary.state,
                &request,
                &cancel,
                &pause_requested,
            )
            .await;
            self.scrub_ephemeral(id);
            return;
        }
        let settings = self.current_settings();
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
            .job_transport(&eph)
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
                        Some(NetError::AuthExpired { status }.to_string()),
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
            Err(err) if err.is_retryable() => {
                let retry_after = match &err {
                    NetError::RateLimited {
                        retry_after_secs, ..
                    } => retry_after_secs.map(Duration::from_secs),
                    _ => None,
                };
                let failure = queue::NetworkFailure {
                    code: err.to_error_code(),
                    message: err.to_string(),
                    known_server: detail.final_url.is_some(),
                    from_zero: false,
                    downloaded_bytes: detail.summary.downloaded_bytes,
                    retry_after,
                };
                self.try_again_later(id, DownloadState::Probing, failure, &cancel)
                    .await;
                return;
            }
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
        let Ok(is_page) = self
            .is_page_instead_of_file(
                &detail.summary.original_url,
                detail.referrer_url.as_deref(),
                &eph,
                &probe,
                &cancel,
            )
            .await
        else {
            let _ = self
                .store
                .update_state(id, DownloadState::Paused, false, None, None)
                .await;
            self.emit_state_change(id, DownloadState::Probing, DownloadState::Paused);
            return;
        };
        if is_page && detail.summary.downloaded_bytes > 0 {
            // What has been received stays: a new link or a sign-in can still finish it.
            let _ = self
                .store
                .update_state(
                    id,
                    DownloadState::AwaitingRefresh,
                    false,
                    Some(ErrorCode::Unauthorized),
                    Some(target::PAGE_INSTEAD_OF_FILE.to_owned()),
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

        // 2. Resume identity validation if durable bytes already exist.
        let (existing_temp, existing_cvs) = self
            .store
            .get_temp_path_and_block_cvs(id)
            .await
            .unwrap_or((None, Vec::new()));

        // An earlier run chose this partial file. Without that the stored path is only a plan, and
        // a file there belongs to another download.
        let stored_target = existing_temp
            .as_deref()
            .filter(|_| detail.final_url.is_some())
            .and_then(|partial| {
                SafeDestPath::from_partial(Path::new(&detail.summary.dest_dir), Path::new(partial))
            });
        let has_partial = stored_target.is_some()
            && (detail.summary.downloaded_bytes > 0
                || existing_temp
                    .as_deref()
                    .is_some_and(|p| Path::new(p).exists()));
        let taken = match stored_target.as_ref().filter(|_| has_partial) {
            Some(target) => self.is_taken(id, target).await,
            None => false,
        };
        // A server that could not send a part of the file cannot continue it either.
        let had_ranges =
            detail.accept_ranges && detail.summary.total_bytes.is_some_and(|total| total > 0);
        let mut effective_restart = restart_from_zero || (has_partial && (taken || !had_ranges));
        if detail.summary.downloaded_bytes > 0 && !effective_restart {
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

        // A folder chosen by the caller (or pinned by a remote refresh) always wins over the row,
        // which an older run may have rewritten. The setting covers a daemon restart.
        let pinned_dest = match eph.explicit_dest_dir.clone() {
            Some(dir) => Some(dir),
            None => self
                .store
                .get_setting(&format!("{FOLDER_KEY}:{id}"))
                .await
                .ok()
                .flatten()
                .map(PathBuf::from),
        };
        let folder_changed = pinned_dest
            .as_deref()
            .is_some_and(|dir| !same_folder(dir, Path::new(&detail.summary.dest_dir)));
        effective_restart |= folder_changed;

        if effective_restart {
            let _ = self.store.reset_progress_for_restart(id).await;
            // A partial in another folder is not this run's to delete.
            if let Some(ref tp) = existing_temp
                && has_partial
                && !folder_changed
                && !taken
            {
                let _ = std::fs::remove_file(tp);
            }
        }

        // 3. Smart Router + SafeDestPath resolution.
        let rules = self.store.list_rules().await.unwrap_or_default();
        let router = match RuleRouter::new(
            PathBuf::from(&settings.default_dest_dir),
            "General",
            rules.clone(),
        ) {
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
        let preserve_existing_dest = has_partial && !effective_restart;
        let explicit_dest = pinned_dest
            .as_deref()
            .or_else(|| preserve_existing_dest.then(|| Path::new(&detail.summary.dest_dir)));
        let route = match router.route(&RouteInput {
            url: &probe.final_url,
            raw_filename: raw_name,
            content_type: probe.content_type.as_deref(),
            total_bytes: probe.total_bytes,
            date_iso: &today,
            explicit_dest_dir: explicit_dest,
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

        let mut safe_dest = route.dest;
        let mut category = route.category;
        if let (true, Some(target)) = (preserve_existing_dest, stored_target) {
            // It goes on in the same file and in the same category.
            safe_dest = target;
            category.clone_from(&detail.summary.category);
        }
        if let Some(ref rule_id) = route.matched_rule_id {
            let rule_name = rules
                .iter()
                .find(|r| r.id.as_deref() == Some(rule_id.as_str()))
                .map(|r| r.name.clone());
            self.emit(DownloadEvent::RuleApplied {
                id: id.to_owned(),
                rule_id: Some(rule_id.clone()),
                rule_name,
                category: category.clone(),
                dest_dir: safe_dest.dest_dir().to_string_lossy().into_owned(),
            });
        }
        // The user can choose before the first byte is there.
        let mut chosen = false;
        if !preserve_existing_dest && let Some(place) = self.chosen_place(id).await {
            if let Err((code, message)) = self.pin_folder(id, place.dest_dir()).await {
                self.fail_download(id, DownloadState::Probing, code, message, true)
                    .await;
                return;
            }
            (safe_dest, chosen) = (place, true);
        }
        // Decided once, before anything is written: a job with data stays in its folder.
        if let (false, Some(size)) = (preserve_existing_dest, probe.total_bytes) {
            let folder = match self.overflow_for_job(id, safe_dest.dest_dir(), size).await {
                Ok(folder) => folder,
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
            if let Some(folder) = folder {
                match self.move_to_overflow(id, &folder, &safe_dest).await {
                    Ok(dest) => {
                        safe_dest = dest;
                        self.tell_overflow(id, &category, &folder);
                    }
                    Err((code, message)) => {
                        self.fail_download(id, DownloadState::Probing, code, message, true)
                            .await;
                        return;
                    }
                }
            }
        }
        // A rule can name it too.
        if self.is_watched(safe_dest.dest_dir()) {
            let (code, why) = (ErrorCode::Conflict, watching::WATCHED.to_owned());
            self.fail_download(id, DownloadState::Probing, code, why, false)
                .await;
            return;
        }
        let choosing = self.target_lock.lock().await;
        if !preserve_existing_dest {
            safe_dest = match self.free_target(id, safe_dest, chosen).await {
                Ok(target) => target,
                Err((code, message)) => {
                    self.fail_download(id, DownloadState::Probing, code, message, false)
                        .await;
                    return;
                }
            };
            // Left by a download that is gone. Its bytes must not become part of this file.
            let _ = std::fs::remove_file(safe_dest.partial_path());
        }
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
                    category,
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
        drop(choosing);
        if is_page {
            self.fail_download(
                id,
                DownloadState::Probing,
                ErrorCode::InvalidUrl,
                target::PAGE_INSTEAD_OF_FILE.to_owned(),
                false,
            )
            .await;
            return;
        }

        // 4. Prepare bounded coalesced storage (.ddpart).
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
        if !resumed_cvs.is_empty() {
            // Verify durably checkpointed 1 MiB blocks in `.ddpart` on resume so
            // external tampering/corruption is detected cleanly before continuing.
            for (block_index, expected_cv) in &resumed_cvs {
                match self
                    .storage
                    .verify_block(&handle, *block_index, *expected_cv)
                    .await
                {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = self.storage.close_for_pause(handle).await;
                        self.fail_download(
                            id,
                            DownloadState::Probing,
                            ErrorCode::LocalFileCorrupted,
                            format!(
                                "partial file block {block_index} failed BLAKE3 integrity check on resume"
                            ),
                            false,
                        )
                        .await;
                        return;
                    }
                    Err(err) => {
                        let _ = self.storage.close_for_pause(handle).await;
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
                }
            }
            if let Err(err) = self
                .storage
                .seed_verified_blocks(&handle, resumed_cvs.clone())
                .await
            {
                warn!(download_id = %id, error = %err, "failed seeding resumed block CVs");
            }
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
        let (transfer_over, stop_move) = (CancellationToken::new(), cancel.child_token());
        let transfer = async {
            let result = self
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
            transfer_over.cancel();
            if !matches!(result, TransferOutcome::Completed { .. }) {
                stop_move.cancel();
            }
            result
        };
        let follow = self.follow_place(id, &handle, probe.total_bytes, &transfer_over, &stop_move);
        let (run_result, safe_dest) = tokio::join!(Box::pin(transfer), follow);

        match run_result {
            TransferOutcome::Completed { total_bytes } => {
                let signature = match self.find_signature(&eph, &probe.final_url, &cancel).await {
                    after_download::FoundSignature::Text(raw) => Some(raw),
                    after_download::FoundSignature::None => None,
                    after_download::FoundSignature::Interrupted => {
                        let _ = self.storage.close_for_pause(handle).await;
                        let _ = self
                            .store
                            .update_state(id, DownloadState::Paused, false, None, None)
                            .await;
                        self.emit_state_change(id, DownloadState::Running, DownloadState::Paused);
                        return;
                    }
                };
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

                // Before the row can say `Finalizing`: recovery renames such a file without
                // another look. A crash here repeats the check on the next run.
                if let Err(message) = self.admit_file(id, signature, &summary.partial_path).await {
                    self.fail_download(
                        id,
                        DownloadState::Verifying,
                        ErrorCode::LocalFileCorrupted,
                        message,
                        false,
                    )
                    .await;
                    return;
                }

                // Mandatory W5 causal barrier: persist `computed_blake3` inside SQLite
                // `Finalizing` transaction BEFORE atomic rename executes!
                if let Err(err) = self
                    .store
                    .mark_finalizing_full(
                        id,
                        &summary.blake3_hex,
                        None,
                        Some(&safe_dest.final_path().to_string_lossy()),
                    )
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
                // The setting is about files that go where they always go.
                let overwrite = settings.overwrite_existing && !self.has_chosen_place(id).await;
                let finalized = match self
                    .storage
                    .commit_finalize(
                        summary,
                        safe_dest,
                        origin,
                        detail.expected_checksum.clone(),
                        overwrite,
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

                // Persist G5 protocol & MOTW mechanism metadata BEFORE marking Completed so
                // any observer reading Completed is guaranteed to see both fields (zero race).
                let motw_label = if cfg!(windows) {
                    Some("Zone.Identifier")
                } else if cfg!(target_os = "macos") {
                    Some("com.apple.quarantine")
                } else if cfg!(target_os = "linux") {
                    Some("user.xdg.origin.url")
                } else {
                    None
                };
                if let Some(motw) = motw_label {
                    let _ = self
                        .store
                        .set_setting(&format!("dl_motw:{id}"), motw.to_owned())
                        .await;
                }
                if let Some(proto) = self
                    .active_protocols
                    .lock()
                    .ok()
                    .and_then(|mut m| m.remove(id))
                {
                    let _ = self
                        .store
                        .set_setting(
                            &format!("dl_proto:{id}"),
                            format!("{proto:?}").to_ascii_lowercase(),
                        )
                        .await;
                }

                self.forget_tries(id);
                // `commit_finalize` has just verified the expected checksum (a mismatch fails the
                // download), so a SHA-256 expectation is now the file's computed SHA-256.
                if let Some(spec) = detail
                    .expected_checksum
                    .as_ref()
                    .filter(|c| c.algo == ChecksumAlgo::Sha256)
                    && let Err(err) = self
                        .store
                        .mark_finalizing_full(
                            id,
                            &finalized.blake3_hex,
                            Some(&spec.hex.to_ascii_lowercase()),
                            None,
                        )
                        .await
                {
                    warn!(download_id = %id, error = %err, "failed recording the verified SHA-256");
                }

                let completed_size = finalized.total_bytes.max(total_bytes);
                self.announce_actions(id, Path::new(&finalized.final_path))
                    .await;
                let place_lock = self.place_locks.lock(id).await;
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
                let final_path = self.settle_place(id, finalized.final_path).await;
                drop(place_lock);

                // Scrub ephemeral auth headers from memory immediately on completion.
                self.scrub_ephemeral(id);
                self.emit_state_change(id, DownloadState::Finalizing, DownloadState::Completed);
                self.emit(DownloadEvent::Completed {
                    id: id.to_owned(),
                    final_path: final_path.clone(),
                    total_bytes: completed_size,
                    blake3_hex: finalized.blake3_hex.clone(),
                });
                // The user can plan an extraction until now.
                if self.has_actions(id, Path::new(&final_path)) {
                    let sha256_hex = detail
                        .expected_checksum
                        .filter(|c| c.algo == ChecksumAlgo::Sha256)
                        .map(|c| c.hex.to_ascii_lowercase());
                    self.start_actions(
                        id,
                        &eph,
                        after_download::CompletedFile {
                            final_url: probe.final_url,
                            path: PathBuf::from(final_path),
                            total_bytes: completed_size,
                            blake3_hex: finalized.blake3_hex,
                            sha256_hex,
                        },
                    );
                }
                // If queue just drained while a session-scoped power action is armed, emit
                // countdown. With actions to do, their task does it.
                self.offer_power_action(1);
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
                        Some(NetError::AuthExpired { status }.to_string()),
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
                network,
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
                if network && retryable {
                    let failure = queue::NetworkFailure {
                        code,
                        message,
                        known_server: true,
                        from_zero: segments.is_empty() && downloaded_bytes > 0,
                        downloaded_bytes,
                        retry_after: None,
                    };
                    self.try_again_later(id, DownloadState::Running, failure, &cancel)
                        .await;
                } else {
                    self.fail_download(id, DownloadState::Running, code, message, retryable)
                        .await;
                }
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
        let host_key = host_port_key(&probe.final_url);
        let learned_cap = if let Some(ref hk) = host_key {
            self.store.get_host_max_conns(hk).await.ok().flatten()
        } else {
            None
        };
        let requested_cap = eph
            .max_conns
            .unwrap_or(settings.default_max_conns_per_download)
            .clamp(1, 16);
        let effective_cap = learned_cap.map_or(requested_cap, |c| requested_cap.min(c));
        let mut ctrl = AdaptiveController::new(
            probe.accept_ranges,
            probe.total_bytes,
            effective_cap,
            probe.ttfb_ms,
            0,
        );
        let epoch_origin = Instant::now();

        let initial_plan = if !restart_from_zero && !detail.segments.is_empty() {
            let cps: Vec<SegmentCheckpoint> = detail
                .segments
                .iter()
                .map(|s| SegmentCheckpoint {
                    segment_id: s.segment_id,
                    start_offset: s.start_offset,
                    end_offset: s.end_offset,
                    verified_cursor: s.verified_cursor,
                    done: s.verified_cursor >= s.end_offset,
                })
                .collect();
            SegmentPlan::from_checkpoints(total_bytes, detail.summary.priority_mode, &cps)
        } else {
            SegmentPlan::new(total_bytes, detail.summary.priority_mode)
        };

        let shared_plan = Arc::new(Mutex::new(initial_plan));
        let bytes_since_checkpoint = Arc::new(AtomicU64::new(0));
        let last_checkpoint_at = Arc::new(Mutex::new(Instant::now()));
        let checkpoint_in_flight = Arc::new(AtomicBool::new(false));
        let streamed_total = Arc::new(AtomicU64::new(0));
        let mut rate_limit_retries: u8 = 0;
        let meter = self.meter(id);
        let transport = self.paced_transport(id, eph);
        // Cross-origin credential hygiene (CVE-2026-64684 + G-P3-2): if the probe
        // redirected to a different origin, never reuse original cookies/auth/full Referer.
        let (worker_referrer, worker_headers) = dm_net::sanitize_for_final_url(
            &detail.summary.original_url,
            &probe.final_url,
            detail.referrer_url.as_deref(),
            &eph.headers,
        );

        loop {
            let now_ms = u64::try_from(epoch_origin.elapsed().as_millis()).unwrap_or(0);
            let done_all = shared_plan.lock().is_ok_and(|p| p.is_complete());
            if done_all {
                return TransferOutcome::Completed { total_bytes };
            }

            let round_cancel = cancel.child_token();
            let seg_bounds: SegBoundsMap = Arc::new(Mutex::new(HashMap::new()));
            let seg_cancels: Arc<Mutex<HashMap<u32, CancellationToken>>> =
                Arc::new(Mutex::new(HashMap::new()));
            let live_progress: LiveProgressMap = Arc::new(Mutex::new(HashMap::new()));
            let hedged_segments: Arc<Mutex<std::collections::HashSet<u32>>> =
                Arc::new(Mutex::new(std::collections::HashSet::new()));
            let peer_bps_bits = Arc::new(AtomicU64::new(0));
            let preview_notify = Arc::new(tokio::sync::Notify::new());
            let mut preview_emitted = false;
            let mut join_set: tokio::task::JoinSet<Result<(u32, bool), WorkerError>> =
                tokio::task::JoinSet::new();

            let spawn_lease =
                |join_set: &mut tokio::task::JoinSet<Result<(u32, bool), WorkerError>>,
                 seg: dm_core::scheduler::SegmentLease,
                 range_start: u64,
                 is_hedge: bool| {
                    let bounds = if is_hedge {
                        seg_bounds
                            .lock()
                            .ok()
                            .and_then(|m| m.get(&seg.id).cloned())
                            .unwrap_or_else(|| Arc::new(Mutex::new((range_start, seg.end))))
                    } else {
                        let b = Arc::new(Mutex::new((range_start, seg.end)));
                        if let Ok(mut m) = seg_bounds.lock() {
                            m.insert(seg.id, Arc::clone(&b));
                        }
                        b
                    };

                    let seg_cancel = if is_hedge {
                        seg_cancels
                            .lock()
                            .ok()
                            .and_then(|sc| sc.get(&seg.id).cloned())
                            .unwrap_or_else(|| round_cancel.child_token())
                    } else {
                        let c = round_cancel.child_token();
                        if let Ok(mut sc) = seg_cancels.lock() {
                            sc.insert(seg.id, c.clone());
                        }
                        c
                    };

                    if !is_hedge && let Ok(mut lp) = live_progress.lock() {
                        lp.insert(seg.id, (range_start, Instant::now(), 0.0, None));
                    }

                    let coalescer_id = if is_hedge {
                        seg.id | HEDGE_COALESCER_FLAG
                    } else {
                        seg.id
                    };

                    spawn_segment_worker(
                        join_set,
                        SegmentWorkerCtx {
                            transport: Arc::clone(&transport),
                            meter: Arc::clone(&meter),
                            storage: Arc::clone(&self.storage),
                            store: Arc::clone(&self.store),
                            events_tx: self.events_tx.clone(),
                            handle: handle.clone(),
                            shared_plan: Arc::clone(&shared_plan),
                            bounds,
                            bytes_since_checkpoint: Arc::clone(&bytes_since_checkpoint),
                            last_checkpoint_at: Arc::clone(&last_checkpoint_at),
                            checkpoint_in_flight: Arc::clone(&checkpoint_in_flight),
                            streamed_total: Arc::clone(&streamed_total),
                            live_progress: Arc::clone(&live_progress),
                            peer_bps_bits: Arc::clone(&peer_bps_bits),
                            preview_notify: Arc::clone(&preview_notify),
                            epoch_origin,
                            dl_id: id.to_owned(),
                            url: probe.final_url.clone(),
                            referrer: worker_referrer.clone(),
                            headers: worker_headers.clone(),
                            proxy: eph.proxy.clone(),
                            allow_private: eph.allow_private_network,
                            http3_mode: settings.http3_mode,
                            if_range: probe.etag.clone().or_else(|| probe.last_modified.clone()),
                            total_bytes,
                            progress_seq: Arc::clone(&self.progress_seq),
                            speeds: self.speeds.clone(),
                            active_protocols: Arc::clone(&self.active_protocols),
                            seg_id: seg.id,
                            seg_start: seg.start,
                            range_start,
                            coalescer_id,
                            is_hedge,
                            worker_cancel: seg_cancel.clone(),
                            seg_cancel,
                        },
                    );
                };

            let fill_workers =
                |join_set: &mut tokio::task::JoinSet<Result<(u32, bool), WorkerError>>,
                 target_conns: u8,
                 cur_ms: u64| {
                    loop {
                        let active_now = shared_plan.lock().map_or(0, |p| p.active_count());
                        if active_now >= usize::from(target_conns.max(1)) {
                            break;
                        }
                        // 1. Prefer highest-priority Pending segment (`PreviewCritical` head+tail first).
                        let pending = shared_plan
                            .lock()
                            .ok()
                            .and_then(|mut p| p.assign_next_pending(cur_ms));
                        if let Some(seg) = pending {
                            spawn_lease(join_set, seg.clone(), seg.cursor, false);
                            continue;
                        }
                        // 2. Otherwise atomically split the best active donor segment at a 1 MiB boundary.
                        let donor_id = shared_plan.lock().ok().and_then(|p| p.pick_split_donor());
                        let Some(donor_id) = donor_id else {
                            break;
                        };
                        let donor_bounds = seg_bounds
                            .lock()
                            .ok()
                            .and_then(|m| m.get(&donor_id).cloned());
                        let Some(donor_bounds) = donor_bounds else {
                            break;
                        };

                        // Serialize donor live-cursor read + upper-bound shrink with donor chunk claims.
                        let child_opt = {
                            let Ok(mut db) = donor_bounds.lock() else {
                                break;
                            };
                            let live_cursor = db.0;
                            let Ok(mut plan) = shared_plan.lock() else {
                                break;
                            };
                            if let Some((new_end, child)) =
                                plan.split_segment_with_live_cursor(donor_id, live_cursor, cur_ms)
                            {
                                db.1 = new_end;
                                Some((new_end, child))
                            } else {
                                None
                            }
                        };
                        if let Some((new_end, child)) = child_opt {
                            debug!(
                                download_id = %id,
                                donor_id,
                                donor_new_end = new_end,
                                child_id = child.id,
                                child_start = child.start,
                                child_end = child.end,
                                target_conns,
                                "dynamically split segment at 1 MiB boundary"
                            );
                            spawn_lease(join_set, child.clone(), child.start, false);
                        } else {
                            break;
                        }
                    }
                };

            fill_workers(&mut join_set, ctrl.target_conns(), now_ms);

            let mut first_err: Option<WorkerError> = None;
            let mut held = false;
            let mut telemetry_tick = tokio::time::interval(TELEMETRY_TICK_INTERVAL);
            telemetry_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            telemetry_tick.tick().await;
            let mut epoch_tick = tokio::time::interval(EPOCH_EVAL_INTERVAL);
            epoch_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            epoch_tick.tick().await;
            let mut prev_streamed = streamed_total.load(Ordering::Relaxed);
            let mut prev_telemetry_at = Instant::now();

            while !join_set.is_empty() {
                tokio::select! {
                    joined = join_set.join_next() => {
                        let Some(joined) = joined else { break; };
                        match joined {
                            Ok(Ok((seg_id, _is_hedge))) => {
                                let emit_preview = shared_plan
                                    .lock()
                                    .is_ok_and(|mut p| p.mark_segment_done(seg_id));
                                if emit_preview && !preview_emitted {
                                    preview_emitted = true;
                                    self.flush_checkpoint_and_emit_preview(
                                        id,
                                        handle,
                                        &shared_plan,
                                    )
                                    .await;
                                }
                                if first_err.is_none() && !round_cancel.is_cancelled() {
                                    let cur_ms = u64::try_from(epoch_origin.elapsed().as_millis())
                                        .unwrap_or(0);
                                    fill_workers(&mut join_set, ctrl.target_conns(), cur_ms);
                                }
                            }
                            Ok(Err(WorkerError::Net(NetError::Cancelled))) => {
                                // Ignore cancellations triggered by a winning sibling hedge
                                // unless the whole round/download was cancelled.
                                if round_cancel.is_cancelled() && first_err.is_none() {
                                    first_err = Some(WorkerError::Net(NetError::Cancelled));
                                }
                            }
                            Ok(Err(err)) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                    round_cancel.cancel();
                                }
                            }
                            Err(join_err) => {
                                if first_err.is_none() {
                                    first_err = Some(WorkerError::Net(NetError::Transport(format!(
                                        "worker panicked: {join_err}"
                                    ))));
                                    round_cancel.cancel();
                                }
                            }
                        }
                    }
                    () = preview_notify.notified(), if !preview_emitted => {
                        preview_emitted = true;
                        self.flush_checkpoint_and_emit_preview(
                            id,
                            handle,
                            &shared_plan,
                        )
                        .await;
                    }
                    _ = telemetry_tick.tick(), if first_err.is_none() && !round_cancel.is_cancelled() => {
                        if transport.pacer().is_on_hold() {
                            // The schedule may hold transfers for hours; a server would drop the
                            // idle connections, and that would look like a failure.
                            held = true;
                            round_cancel.cancel();
                            continue;
                        }
                        meter.connections(Connections {
                            active: u8::try_from(join_set.len()).unwrap_or(u8::MAX),
                            cap: ctrl.host_cap(),
                            cap_learned: ctrl.host_cap() < requested_cap,
                        });
                        let cur_streamed = streamed_total.load(Ordering::Relaxed);
                        let delta = cur_streamed.saturating_sub(prev_streamed);
                        let elapsed_ms = prev_telemetry_at.elapsed().as_secs_f64() * 1000.0;
                        prev_streamed = cur_streamed;
                        prev_telemetry_at = Instant::now();
                        #[allow(clippy::cast_precision_loss)]
                        let sample_bps = if elapsed_ms > 1.0 {
                            (delta as f64) * 1000.0 / elapsed_ms
                        } else {
                            0.0
                        };
                        ctrl.record_telemetry(sample_bps, Some(probe.ttfb_ms));

                        // Check speculative slow-tail straggler hedging (`<= 4 MiB`, `< 20%` EWMA or idle `>= 3 s`).
                        let cur_ms = u64::try_from(epoch_origin.elapsed().as_millis()).unwrap_or(0);
                        let hedge_candidate = shared_plan.lock().ok().and_then(|plan| {
                            let mut unfinished = plan.segments().iter().filter(|s| !s.is_done());
                            let sole = unfinished.next()?.clone();
                            if unfinished.next().is_some() {
                                return None;
                            }
                            Some(sole)
                        });
                        // Under a speed limit every worker looks slow, and a second copy of the
                        // tail would only use up the limit.
                        let limited = transport.pacer().limit().is_some();
                        if let Some(sole) = hedge_candidate.filter(|_| !limited) {
                            let already_hedged = hedged_segments
                                .lock()
                                .is_ok_and(|h| h.contains(&sole.id));
                            if !already_hedged
                                && let Some((cur, last_prog, worker_bps, stall_since)) = live_progress
                                    .lock()
                                    .ok()
                                    .and_then(|lp| lp.get(&sole.id).copied())
                            {
                                let rem = sole.end.saturating_sub(cur);
                                let peer_bps = ctrl
                                    .ewma_bps()
                                    .max(f64::from_bits(peer_bps_bits.load(Ordering::Relaxed)));
                                let idle =
                                    last_prog.elapsed() >= Duration::from_millis(HEDGE_STALL_MS);
                                let slow_now = peer_bps > 0.0
                                    && worker_bps < HEDGE_SPEED_RATIO * peer_bps;
                                let slow_stalled = if slow_now {
                                    let since = stall_since.unwrap_or_else(Instant::now);
                                    if stall_since.is_none()
                                        && let Ok(mut lp) = live_progress.lock()
                                        && let Some(entry) = lp.get_mut(&sole.id)
                                    {
                                        entry.3 = Some(since);
                                    }
                                    since.elapsed() >= Duration::from_millis(HEDGE_STALL_MS)
                                } else {
                                    if stall_since.is_some()
                                        && let Ok(mut lp) = live_progress.lock()
                                        && let Some(entry) = lp.get_mut(&sole.id)
                                    {
                                        entry.3 = None;
                                    }
                                    false
                                };
                                if rem > 0 && rem <= HEDGE_MAX_REM_BYTES && (idle || slow_stalled) {
                                    if let Ok(mut h) = hedged_segments.lock() {
                                        h.insert(sole.id);
                                    }
                                    info!(
                                        download_id = %id,
                                        segment_id = sole.id,
                                        hedge_start = cur,
                                        remaining_bytes = rem,
                                        now_ms = cur_ms,
                                        "triggering speculative tail-chunk hedge"
                                    );
                                    spawn_lease(&mut join_set, sole, cur, true);
                                }
                            }
                        }
                    }
                    _ = epoch_tick.tick(), if first_err.is_none() && !round_cancel.is_cancelled() => {
                        let cur_ms = u64::try_from(epoch_origin.elapsed().as_millis()).unwrap_or(0);
                        let max_rem = {
                            if let Ok(m) = seg_bounds.lock() {
                                let pairs: Vec<(u32, u64)> = m
                                    .iter()
                                    .filter_map(|(&sid, b)| b.lock().ok().map(|g| (sid, g.0)))
                                    .collect();
                                if let Ok(mut plan) = shared_plan.lock() {
                                    for (sid, live_cur) in pairs {
                                        plan.sync_live_cursor(sid, live_cur);
                                    }
                                    plan.max_splittable_remaining()
                                } else {
                                    0
                                }
                            } else {
                                0
                            }
                        };
                        let prev_target = ctrl.target_conns();
                        let new_target = ctrl.evaluate_epoch(cur_ms, max_rem);
                        if new_target != prev_target {
                            info!(
                                download_id = %id,
                                prev_target,
                                new_target,
                                ewma_bps = ctrl.ewma_bps(),
                                max_rem,
                                "adaptive concurrency epoch adjusted target workers"
                            );
                        }
                        fill_workers(&mut join_set, new_target, cur_ms);
                    }
                }
            }

            let final_segments = shared_plan
                .lock()
                .map(|p| p.to_checkpoints())
                .unwrap_or_default();
            let downloaded_bytes: u64 = final_segments
                .iter()
                .map(|s| s.verified_cursor.saturating_sub(s.start_offset))
                .sum();

            match first_err {
                None => return TransferOutcome::Completed { total_bytes },
                Some(WorkerError::Net(NetError::Cancelled)) if held && !cancel.is_cancelled() => {
                    self.park_segments(id, handle, &shared_plan, downloaded_bytes, &final_segments)
                        .await;
                    tokio::select! {
                        () = transport.pacer().wait_while_on_hold() => {}
                        () = cancel.cancelled() => {
                            return TransferOutcome::Paused {
                                downloaded_bytes,
                                segments: final_segments,
                            };
                        }
                    }
                }
                Some(WorkerError::Net(NetError::RateLimited {
                    status,
                    retry_after_secs,
                })) if rate_limit_retries < MAX_RATE_LIMIT_RETRIES && !cancel.is_cancelled() => {
                    rate_limit_retries = rate_limit_retries.saturating_add(1);
                    let cur_ms = u64::try_from(epoch_origin.elapsed().as_millis()).unwrap_or(0);
                    let actions = ctrl.on_rate_limit(retry_after_secs, cur_ms);
                    let mut wait_ms: u64 = 1_000;
                    for action in actions {
                        match action {
                            SchedulerAction::UpdateHostPolicy { learned_max_conns } => {
                                if let Some(ref hk) = host_key {
                                    let _ = self
                                        .store
                                        .upsert_host_max_conns(hk, learned_max_conns)
                                        .await;
                                }
                                info!(
                                    download_id = %id,
                                    host = host_key.as_deref().unwrap_or("-"),
                                    status,
                                    learned_max_conns,
                                    "persisted lowered host_policies cap after rate limit"
                                );
                            }
                            SchedulerAction::BackoffUntil { resume_at_ms } => {
                                wait_ms = resume_at_ms.saturating_sub(cur_ms);
                            }
                        }
                    }
                    meter.throttled(status, Duration::from_millis(wait_ms));
                    self.park_segments(id, handle, &shared_plan, downloaded_bytes, &final_segments)
                        .await;
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                        () = cancel.cancelled() => {
                            return TransferOutcome::Paused {
                                downloaded_bytes,
                                segments: final_segments,
                            };
                        }
                    }
                }
                Some(WorkerError::Net(NetError::Cancelled))
                    if pause_requested.load(Ordering::SeqCst)
                        || self.shutdown_token.is_cancelled()
                        || cancel.is_cancelled() =>
                {
                    return TransferOutcome::Paused {
                        downloaded_bytes,
                        segments: final_segments,
                    };
                }
                Some(WorkerError::Net(NetError::AuthExpired { status })) => {
                    return TransferOutcome::AwaitingRefresh {
                        status,
                        downloaded_bytes,
                        segments: final_segments,
                    };
                }
                Some(WorkerError::Net(NetError::HttpStatus { status: 412 })) => {
                    return TransferOutcome::Failed {
                        code: ErrorCode::RemoteFileChanged,
                        message:
                            "server returned 200 OK instead of 206 Partial Content on ranged resume"
                                .to_owned(),
                        retryable: false,
                        network: true,
                        downloaded_bytes,
                        segments: final_segments,
                    };
                }
                Some(WorkerError::Storage(err)) => {
                    return TransferOutcome::Failed {
                        code: err.to_error_code(),
                        message: err.to_string(),
                        retryable: err.is_retryable(),
                        network: false,
                        downloaded_bytes,
                        segments: final_segments,
                    };
                }
                Some(WorkerError::Net(err)) => {
                    return TransferOutcome::Failed {
                        code: err.to_error_code(),
                        message: err.to_string(),
                        retryable: err.is_retryable(),
                        network: true,
                        downloaded_bytes,
                        segments: final_segments,
                    };
                }
            }
        }
    }

    /// Between two rounds of workers: unfinished segments wait again, and what is on disk is
    /// recorded.
    async fn park_segments(
        &self,
        id: &str,
        handle: &dm_core::traits::PreparedFileHandle,
        shared_plan: &Mutex<SegmentPlan>,
        downloaded_bytes: u64,
        segments: &[SegmentCheckpoint],
    ) {
        if let Ok(mut plan) = shared_plan.lock() {
            plan.reset_active_to_pending();
        }
        if let Ok(cvs) = self.storage.flush_and_sync(handle).await {
            let _ = self
                .store
                .commit_checkpoint(id, downloaded_bytes, segments, &cvs)
                .await;
        }
    }

    async fn flush_checkpoint_and_emit_preview(
        &self,
        id: &str,
        handle: &dm_core::traits::PreparedFileHandle,
        shared_plan: &Arc<Mutex<SegmentPlan>>,
    ) {
        if let Ok(cvs) = self.storage.flush_and_sync(handle).await {
            let snapshot = shared_plan
                .lock()
                .map(|p| p.to_checkpoints())
                .unwrap_or_default();
            let dl_bytes: u64 = snapshot
                .iter()
                .map(|s| s.verified_cursor.saturating_sub(s.start_offset))
                .sum();
            let _ = self
                .store
                .commit_checkpoint(id, dl_bytes, &snapshot, &cvs)
                .await;
            // Read now: the run can have chosen another name, or have moved to another drive.
            let Ok(now) = self.store.get_download(id).await else {
                return;
            };
            let temp_path = Path::new(&now.summary.dest_dir)
                .join(format!("{}.ddpart", now.summary.filename))
                .to_string_lossy()
                .into_owned();
            info!(download_id = %id, temp_path = %temp_path, "HeadTailPreview zones verified; emitting MediaPreviewReady");
            self.emit(DownloadEvent::MediaPreviewReady {
                id: id.to_owned(),
                temp_path,
            });
        }
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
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
        let (stream_referrer, stream_headers) = dm_net::sanitize_for_final_url(
            &detail.summary.original_url,
            &probe.final_url,
            detail.referrer_url.as_deref(),
            &eph.headers,
        );
        let transport = self.paced_transport(id, eph);
        let mut stream = match transport
            .open_range_stream_with_cancel(
                RangeRequest {
                    url: probe.final_url.clone(),
                    referrer_url: stream_referrer,
                    headers: stream_headers,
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
                    network: true,
                    downloaded_bytes: 0,
                    segments: Vec::new(),
                };
            }
        };

        let meter = self.meter(id);
        meter.connections(Connections {
            active: 1,
            cap: 1,
            cap_learned: false,
        });
        let protocol = stream.negotiated_protocol();
        if let Ok(mut protocols) = self.active_protocols.lock() {
            protocols.insert(id.to_owned(), protocol);
        }
        let report = self.reporter(id, 0).over(protocol);
        let mut offset: u64 = 0;
        loop {
            let asked = Instant::now();
            let Some(chunk_res) = stream.next_chunk().await else {
                break;
            };
            let network = asked.elapsed();
            let bytes = chunk_res.as_ref().map_or(0, bytes::Bytes::len);
            let limit = cancel
                .run_until_cancelled(transport.pacer().take(bytes))
                .await
                .unwrap_or_default();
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
                    let writing = Instant::now();
                    let written = self.storage.write_chunk(handle, 0, offset, chunk).await;
                    meter.record(Work {
                        bytes: len,
                        network,
                        limit,
                        disk: writing.elapsed(),
                    });
                    if let Err(err) = written {
                        return TransferOutcome::Failed {
                            code: err.to_error_code(),
                            message: err.to_string(),
                            retryable: err.is_retryable(),
                            network: false,
                            downloaded_bytes: offset,
                            segments: Vec::new(),
                        };
                    }
                    offset = offset.saturating_add(len);
                    report.send(offset, probe.total_bytes, 1, false);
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
                        network: true,
                        downloaded_bytes: offset,
                        segments: Vec::new(),
                    };
                }
            }
        }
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
        warn!(download_id = %id, ?code, error = %message, "download failed");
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
        /// The server or the network failed, not this computer.
        network: bool,
        downloaded_bytes: u64,
        segments: Vec<SegmentCheckpoint>,
    },
}

fn remote_row_to_record(row: dm_db::RemoteKeyRow) -> Option<RemoteKeyRecord> {
    Some(RemoteKeyRecord {
        scope: dm_protocol::v1::RemoteScope::parse(&row.scope)?,
        id8: row.id8,
        label: row.label,
        phc: row.phc,
        created_at: row.created_at,
        last_used_at: row.last_used_at,
        revoked_at: row.revoked_at,
    })
}

/// Local newtype adapter implementing [`DaemonService`] around `Arc<DownloadManager>`.
#[derive(Clone)]
pub struct DaemonServiceAdapter(pub Arc<DownloadManager>);

/// The job config a remote refresh runs with: only what the caller sent, no proxy, no private
/// network, and the stored folder and name pinned.
fn remote_refresh_config(
    stored: &EphemeralJobConfig,
    headers: BTreeMap<String, Redacted<String>>,
    dest_dir: PathBuf,
    filename: String,
) -> EphemeralJobConfig {
    EphemeralJobConfig {
        headers,
        proxy: None,
        allow_private_network: false,
        explicit_dest_dir: Some(dest_dir),
        explicit_filename: Some(filename),
        allowed_hosts: stored.allowed_hosts.clone(),
        max_conns: stored.max_conns,
    }
}

/// Checks the host list of a new download. Other schemes choose hosts of their own, so a list
/// with one of them is refused rather than ignored.
fn job_host_list(url: &str, hosts: Option<&[String]>) -> Result<Option<AllowedHosts>, ApiError> {
    let Some(hosts) = hosts else {
        return Ok(None);
    };
    let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "allowed_hosts needs an http or https URL",
        ));
    }
    AllowedHosts::new(hosts)
        .map(Some)
        .map_err(|e| ApiError::bad_request(ErrorCode::InvalidUrl, e.to_string()))
}

/// The metadata handed to `post_hook` plugins: never a path, URL or header.
#[cfg(feature = "plugins")]
fn completed_metadata(
    detail: Option<&DownloadDetail>,
    filename: String,
    total_bytes: u64,
    blake3: String,
) -> crate::plugins_api::CompletedMetadata {
    crate::plugins_api::CompletedMetadata {
        filename,
        total_bytes,
        blake3,
        sha256: detail
            .and_then(|d| d.computed_sha256.clone())
            .unwrap_or_default(),
        category: detail
            .map(|d| d.summary.category.to_ascii_lowercase())
            .unwrap_or_default(),
    }
}

#[cfg(feature = "plugins")]
fn plugins_ready(
    service: Option<crate::plugins_api::PluginService>,
) -> Result<crate::plugins_api::PluginService, ApiError> {
    service.ok_or_else(|| ApiError::internal("plugin support is unavailable"))
}

/// A title as the name of a file that has no ending yet. Without one, a title such as "Dr. No and the
/// others" would lose its end.
fn title_as_name(title: &str) -> String {
    let name = format!("{}.mp4", title.replace(['/', '\\'], "_"));
    let mut name = dm_core::sanitize::sanitize_filename(&name);
    name.truncate(name.len().saturating_sub(".mp4".len()));
    name
}

/// RF-2: a remote caller reaches no private network, chooses no proxy, and keeps the output and
/// its staging folder (which sits beside it) inside the root.
fn confine_remote_stream(
    mut req: dm_protocol::v1::StreamEnqueueRequest,
) -> Result<dm_protocol::v1::StreamEnqueueRequest, ApiError> {
    if dm_ipc::caller::is_remote() {
        req.allow_private_network = false;
        if req.proxy.is_some() {
            return Err(remote_proxy_error());
        }
        req.dest_dir = dm_ipc::caller::jail_optional_dir(req.dest_dir.as_deref())?;
        dm_ipc::caller::check_remote_file_name(req.filename.as_deref())?;
    }
    Ok(req)
}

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
                insecure: mgr.remote_insecure.load(Ordering::SeqCst),
                supports_allowed_hosts: true,
                replaced: mgr.program.is_replaced(),
                can_restart: Some(mgr.can_restart().await),
            })
        })
    }

    fn stats(&self) -> BoxFuture<'_, Result<DownloadStatsResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let (counts_by_state, counts_by_category) =
                mgr.store.get_stats().await.map_err(db_to_api_error)?;
            let active = mgr
                .running
                .lock()
                .map_or(0, |m| u64::try_from(m.len()).unwrap_or(0));
            let queued = mgr
                .pending_queue
                .lock()
                .map_or(0, |q| u64::try_from(q.len()).unwrap_or(0));
            let global_bps = mgr.speeds.total();
            let eff = mgr.effective_limit();
            Ok(DownloadStatsResponse {
                counts_by_state,
                counts_by_category,
                global_bps,
                active,
                queued,
                effective_max_bps: eff.max_bps,
                throttle_reason: Some(eff.reason),
                metered_status: mgr.metered.status(),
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

    #[allow(clippy::too_many_lines)]
    fn enqueue(&self, req: EnqueueRequest) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote() {
                // Remote callers: no private-network access, destination confined to the jail root.
                req.allow_private_network = false;
                req.dest_dir = dm_ipc::caller::jail_optional_dir(req.dest_dir.as_deref())?;
                // A proxy endpoint may be a private address, so a remote-chosen one would reach
                // the daemon's own network.
                if req.proxy.is_some() {
                    return Err(remote_proxy_error());
                }
                // These schemes sign or log in with vault secrets on a host the URL names.
                let lower = req.url.trim().to_ascii_lowercase();
                if ["ftp://", "ftps://", "sftp://", "s3://", "hf://", "gh://"]
                    .iter()
                    .any(|scheme| lower.starts_with(scheme))
                {
                    return Err(dm_ipc::caller::local_only_error(
                        "downloads that use vault credentials (ftp, sftp, s3, hf, gh) can only be added locally",
                    ));
                }
            }
            mgr.refuse_watched(req.dest_dir.as_deref())?;
            let trimmed_url = req.url.trim().to_owned();
            let allowed_hosts = job_host_list(&trimmed_url, req.allowed_hosts.as_deref())?;
            if let Some(key) = req.idempotency_key.as_deref() {
                handoff::check_idempotency_key(key, &trimmed_url)?;
            }
            let mut uses_vault = false;
            let mut typed = None;
            // Direct scheme dispatch for sftp://, ftps://, ftp:// using SecretVault credentials.
            if trimmed_url.starts_with("sftp://")
                || trimmed_url.starts_with("ftps://")
                || trimmed_url.starts_with("ftp://")
            {
                // Validate synchronously BEFORE touching SQLite: control characters, embedded
                // passwords, directory paths and traversal file names are rejected with `400`,
                // and only the credential-free origin is ever persisted.
                let direct = validate_direct_transfer_url(&trimmed_url)?;
                let settings = mgr.current_settings();
                let dest_dir = req
                    .dest_dir
                    .as_deref()
                    .map_or_else(|| PathBuf::from(&settings.default_dest_dir), PathBuf::from);
                let id = uuid::Uuid::now_v7().to_string();
                // These jobs cannot take another name, and two of them must not share a file.
                let _choosing = mgr.target_lock.lock().await;
                let target = resolve_safe_dest(&dest_dir, &direct.filename)
                    .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;
                if mgr.is_taken(&id, &target).await {
                    return Err(ApiError::conflict(
                        ErrorCode::Conflict,
                        "another unfinished download in this folder has the same name",
                    ));
                }
                if let Some(kind) = ResumeKind::from_scheme(direct.scheme) {
                    let mut desc = ResumeDescriptor::new(kind, &dest_dir);
                    desc.allow_private_network = req.allow_private_network;
                    desc.allow_plaintext_ftp = req.scheme.allow_plaintext_ftp;
                    desc.username.clone_from(&direct.username);
                    mgr.protocols
                        .persist_resume(&mgr.store, &id, desc, None)
                        .await?;
                }
                let state = if req.start_paused {
                    DownloadState::Paused
                } else {
                    DownloadState::Queued
                };
                let inserted = mgr
                    .store
                    .insert_download(NewDownloadRecord {
                        id: Some(id.clone()),
                        state,
                        scheme: direct.scheme.to_owned(),
                        original_url: direct.sanitized_origin,
                        referrer_url: req.referrer_url.clone(),
                        source_title: req.source_title.clone(),
                        filename: direct.filename,
                        dest_dir: dest_dir.to_string_lossy().into_owned(),
                        final_path: None,
                        temp_path: None,
                        total_bytes: None,
                        priority_mode: PriorityMode::Sequential,
                        expected_checksum: req.expected_checksum.clone(),
                        category: "transfer".to_owned(),
                        tags: req.tags.clone(),
                        notes: req.notes.clone().unwrap_or_default(),
                    })
                    .await;
                if let Err(err) = inserted {
                    mgr.protocols.scrub_resume(&mgr.store, &id).await;
                    return Err(db_to_api_error(err));
                }
                mgr.keep_request(&id, again::storable(&req)).await?;
                mgr.set_own_limit(&id, req.max_bps).await?;
                if !req.start_paused {
                    mgr.spawn_download_runner(id.clone(), false);
                }
                return Ok(EnqueueResponse {
                    id,
                    state,
                    dedup_warning: None,
                });
            }
            // Zero-SDK cloud URI resolution (`s3://`, `hf://`, `gh://`) via SecretVault.
            if trimmed_url.starts_with("s3://")
                || trimmed_url.starts_with("hf://")
                || trimmed_url.starts_with("gh://")
            {
                let resolved = mgr
                    .protocols
                    .resolve_cloud_uri(
                        &trimmed_url,
                        mgr.postproc.processor.vault.as_ref(),
                        req.allow_private_network,
                        &req.scheme,
                        mgr.shutdown_token.child_token(),
                    )
                    .await?;
                typed = again::storable(&req);
                apply_resolved_cloud_target(&mut req, resolved);
                uses_vault = true;
            }
            let parsed_url = validate_request_url(&req.url, req.allow_private_network)
                .map_err(net_to_api_error)?;
            if let Some(hosts) = &allowed_hosts {
                hosts.check(&parsed_url).map_err(net_to_api_error)?;
            }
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

            let id = uuid::Uuid::now_v7().to_string();
            // Held until the download is stored, so that a second request with this key waits.
            let _key_unit = match req.idempotency_key.as_deref() {
                Some(key) => {
                    let unit = mgr.enqueue_key_lock.lock().await;
                    match mgr
                        .store
                        .claim_enqueue_key(key, &trimmed_url, &id)
                        .await
                        .map_err(db_to_api_error)?
                    {
                        EnqueueKeyClaim::Claimed => {}
                        EnqueueKeyClaim::Existing(id) => {
                            let detail =
                                mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
                            return Ok(EnqueueResponse {
                                id,
                                state: detail.summary.state,
                                dedup_warning: None,
                            });
                        }
                        EnqueueKeyClaim::Conflict => {
                            return Err(ApiError::conflict(
                                ErrorCode::Conflict,
                                "this idempotency_key was already used with another URL",
                            ));
                        }
                    }
                    Some(unit)
                }
                None => None,
            };
            if uses_vault {
                mgr.store
                    .set_setting(
                        &format!("{}:{id}", handoff::VAULT_JOB_KEY),
                        "true".to_owned(),
                    )
                    .await
                    .map_err(db_to_api_error)?;
            }
            mgr.keep_request(&id, typed).await?;
            // The chosen folder (no secret) is persisted, so a restart cannot move the file.
            if let Some(ref dir) = req.dest_dir {
                mgr.store
                    .set_setting(&format!("{FOLDER_KEY}:{id}"), dir.clone())
                    .await
                    .map_err(db_to_api_error)?;
            }

            // So is the name: the download may start only after a restart.
            if let Some(ref name) = req.filename {
                mgr.store
                    .set_setting(&format!("{NAME_KEY}:{id}"), name.clone())
                    .await
                    .map_err(db_to_api_error)?;
            }

            if let Some(folder) = mgr.caller_overflow() {
                mgr.store
                    .set_setting(&format!("{}:{id}", after_download::OVERFLOW_KEY), folder)
                    .await
                    .map_err(db_to_api_error)?;
            }

            if let Some(hosts) = &allowed_hosts {
                let list = serde_json::to_string(hosts.as_slice())
                    .map_err(|e| ApiError::internal(e.to_string()))?;
                mgr.store
                    .set_setting(&format!("{HOSTS_KEY}:{id}"), list)
                    .await
                    .map_err(db_to_api_error)?;
            }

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
                        explicit_dest_dir: req.dest_dir.map(PathBuf::from),
                        explicit_filename: req.filename,
                        allowed_hosts,
                    },
                );
            }

            let inserted = mgr
                .store
                .insert_download(NewDownloadRecord {
                    id: Some(id.clone()),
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
                .await;
            if let Err(err) = inserted {
                mgr.scrub_ephemeral(&id);
                mgr.delete_download_settings(&id).await;
                // There is no download, but its idempotency key goes too.
                let _ = mgr.store.delete_download(&id).await;
                return Err(db_to_api_error(err));
            }

            mgr.set_own_limit(&id, req.max_bps).await?;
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
        filter: ListFilter,
        limit: u32,
        cursor: Option<String>,
    ) -> BoxFuture<'_, Result<ListDownloadsResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut items = mgr
                .store
                .list_downloads(&filter, limit, cursor.as_deref())
                .await
                .map_err(db_to_api_error)?;
            mgr.add_reasons(&mut items);
            for item in &mut items {
                mgr.add_live_bytes(item);
            }
            target::look_for_files(&mut items).await;
            let next_cursor = if items.len() == usize::try_from(limit).unwrap_or(0) {
                items.last().map(|d| d.id.clone())
            } else {
                None
            };
            Ok(ListDownloadsResponse { items, next_cursor })
        })
    }

    fn diagnose(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadDiagnostics, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.diagnose(id).await })
    }

    fn recent_folders(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::RecentFoldersResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.recent_folders().await })
    }

    fn download_peers(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::DownloadPeersResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let scheme = mgr
                .store
                .get_download_scheme(&id)
                .await
                .map_err(db_to_api_error)?
                .ok_or_else(|| ApiError::not_found(format!("download `{id}` not found")))?;
            if scheme != "torrent" {
                return Ok(dm_protocol::v1::DownloadPeersResponse::not_torrent(id));
            }
            let snap = mgr.protocols.peer_snapshot(&id).unwrap_or_default();
            Ok(dm_protocol::v1::DownloadPeersResponse {
                id,
                is_torrent: true,
                peer_count: snap.peer_count,
                peers: snap
                    .peers
                    .iter()
                    .map(|p| dm_protocol::v1::PeerInfoView {
                        addr: p.addr.to_string(),
                        bytes_downloaded: p.bytes,
                        bytes_uploaded: p.uploaded,
                        connected: p.connected,
                        evicted: p.evicted,
                    })
                    .collect(),
                peers_redacted: false,
                bytes_from_peers: snap.bytes_from_peers,
                bytes_from_webseeds: snap.bytes_from_webseeds,
                webseeds: snap
                    .webseeds
                    .iter()
                    .map(|w| dm_protocol::v1::WebSeedStatusView {
                        host: w.host.clone(),
                        bytes_downloaded: w.bytes,
                        evicted: w.evicted,
                    })
                    .collect(),
            })
        })
    }

    fn get_download(&self, id: String) -> BoxFuture<'_, Result<DownloadDetail, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            mgr.add_reasons(std::slice::from_mut(&mut detail.summary));
            mgr.add_live_bytes(&mut detail.summary);
            if detail.summary.state == DownloadState::Completed {
                let presence = mgr
                    .store
                    .refresh_file_presence(&id)
                    .await
                    .unwrap_or(detail.summary.file_presence);
                detail.summary.file_presence = presence;
            }
            detail.protocol = mgr
                .active_protocols
                .lock()
                .ok()
                .and_then(|m| m.get(&id).copied());
            if detail.protocol.is_none()
                && let Ok(Some(saved)) = mgr.store.get_setting(&format!("dl_proto:{id}")).await
            {
                detail.protocol = match saved.as_str() {
                    "h1" => Some(ProtocolKind::H1),
                    "h2" => Some(ProtocolKind::H2),
                    "h3" => Some(ProtocolKind::H3),
                    _ => None,
                };
            }
            detail.motw_mechanism = mgr
                .store
                .get_setting(&format!("dl_motw:{id}"))
                .await
                .ok()
                .flatten();
            mgr.add_after_download(&mut detail).await;
            if !dm_ipc::caller::is_remote() {
                mgr.add_local_details(&mut detail).await;
            }
            Ok(detail)
        })
    }

    fn pause(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let row = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            if row.summary.state == DownloadState::Completed {
                return mgr.stop_sharing(&id).await;
            }
            mgr.remove_from_queue(&id);
            let running = mgr.running.lock().ok().and_then(|mut m| m.remove(&id));
            let was_running = running.is_some();
            if let Some(entry) = running {
                entry.pause_requested.store(true, Ordering::SeqCst);
                entry.cancel.cancel();
                let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
            }
            // Again: the run that just ended may have put it in the line after a network failure.
            let waited = mgr.remove_from_queue(&id);
            mgr.forget_tries(&id);
            if waited || !was_running {
                let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
                if detail.summary.state != DownloadState::Paused {
                    mgr.store
                        .update_state(&id, DownloadState::Paused, false, None, None)
                        .await
                        .map_err(db_to_api_error)?;
                    mgr.emit_state_change(&id, detail.summary.state, DownloadState::Paused);
                }
            }
            // From now on it is the user's pause, whoever paused it before.
            mgr.release_metered([id.as_str()]).await;
            Ok(())
        })
    }

    fn pause_all(&self) -> BoxFuture<'_, Result<u32, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.queues.release_all();
            mgr.hold_sharing(true);
            let queued_ids: Vec<String> = mgr
                .pending_queue
                .lock()
                .ok()
                .map(|mut q| q.drain(..).map(|w| w.id).collect())
                .unwrap_or_default();
            let entries: Vec<(String, RunningTaskEntry)> = mgr
                .running
                .lock()
                .ok()
                .map(|mut m| m.drain().collect())
                .unwrap_or_default();
            let running_ids: Vec<String> = entries.iter().map(|(id, _)| id.clone()).collect();

            for (_, entry) in &entries {
                entry.pause_requested.store(true, Ordering::SeqCst);
                entry.cancel.cancel();
            }
            for (id, entry) in entries {
                let _ = tokio::time::timeout(Duration::from_secs(3), entry.handle).await;
                // The run that just ended may have put it in the line after a network failure.
                mgr.remove_from_queue(&id);
            }

            let mut affected_ids = std::collections::HashSet::new();

            // Persist `Paused` (dirty = false) and emit `StateChanged` for every drained queued/running item.
            for id in queued_ids.into_iter().chain(running_ids) {
                if !affected_ids.insert(id.clone()) {
                    continue;
                }
                if let Ok(detail) = mgr.store.get_download(&id).await {
                    let prev = detail.summary.state;
                    if !matches!(
                        prev,
                        DownloadState::Paused
                            | DownloadState::Completed
                            | DownloadState::Cancelled
                            | DownloadState::Failed
                    ) && mgr
                        .store
                        .update_state(&id, DownloadState::Paused, false, None, None)
                        .await
                        .is_ok()
                    {
                        mgr.emit_state_change(&id, prev, DownloadState::Paused);
                    }
                }
                mgr.speeds.forget(&id);
            }

            // "Pause all" also turns every automatic pause into the user's.
            let automatic = mgr.metered.paused();
            mgr.release_metered(automatic.iter().map(String::as_str))
                .await;
            Ok(u32::try_from(affected_ids.len()).unwrap_or(u32::MAX))
        })
    }

    fn resume(&self, id: String, req: ResumeRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            let state = detail.summary.state;
            if !matches!(state, DownloadState::Completed | DownloadState::Cancelled) {
                if let Some(ratio) = req.seed_ratio {
                    mgr.set_share_ratio(&id, ratio).await?;
                }
                if let Some(bps) = req.max_bps {
                    mgr.set_own_limit(&id, Some(bps)).await?;
                }
                if (req.max_bps.is_some() || req.seed_ratio.is_some())
                    && req.queue.is_none()
                    && req.place.is_none()
                    && !req.restart_from_zero
                {
                    return Ok(());
                }
                if let Some(queue) = &req.queue {
                    mgr.move_to_queue(&id, queue).await?;
                }
            }
            match state {
                DownloadState::Paused | DownloadState::Failed | DownloadState::Queued => {
                    if mgr.running.lock().is_ok_and(|m| m.contains_key(&id)) {
                        return Ok(());
                    }
                    if let Some(place) = &req.place
                        && *place != LinePlace::First
                        && !req.restart_from_zero
                        && mgr.is_queued(&id)
                    {
                        return mgr.move_in_line(&id, place).await;
                    }
                    // Restarting deletes the partial file.
                    if req.restart_from_zero && mgr.deletable_files(&id).await?.is_none() {
                        return Err(dm_ipc::caller::outside_root_error());
                    }
                    // Resumed here, so it is no longer only the remote's.
                    mgr.store
                        .delete_setting(&format!("{}:{id}", handoff::HANDOFF_KEY))
                        .await
                        .map_err(db_to_api_error)?;
                    mgr.override_metered(&id).await;
                    mgr.forget_tries(&id);
                    mgr.show_waiting(&id, state).await;
                    mgr.spawn_download_runner(id.clone(), req.restart_from_zero);
                    match &req.place {
                        Some(place) => mgr.move_in_line(&id, place).await,
                        None => Ok(()),
                    }
                }
                DownloadState::Running | DownloadState::Probing
                    if req.queue.is_some() || req.place.is_some() =>
                {
                    Ok(())
                }
                DownloadState::Completed if req.seed_ratio.is_some() => {
                    mgr.share(&detail.summary, req.seed_ratio.unwrap_or_default())
                        .await
                }
                // Not for a remote caller: the request has what the user of this computer gave it.
                DownloadState::Completed | DownloadState::Cancelled
                    if req.restart_from_zero && !dm_ipc::caller::is_remote() =>
                {
                    self.download_again(detail).await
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
            let paused_ids = mgr
                .store
                .list_paused_ids_in_order(500)
                .await
                .map_err(db_to_api_error)?;
            mgr.hold_sharing(false);
            let mut started = mgr.hurry_retries();
            for id in paused_ids {
                let already_running = mgr.running.lock().is_ok_and(|m| m.contains_key(&id));
                let already_queued = mgr.is_queued(&id);
                // A handed-off download belongs to the remote until it is resumed by itself.
                let handed_off = mgr.has_mark(handoff::HANDOFF_KEY, &id).await?;
                if !already_running && !already_queued && !handed_off {
                    // Restarting deletes the partial file.
                    if restart_from_zero && !matches!(mgr.deletable_files(&id).await, Ok(Some(_))) {
                        continue;
                    }
                    mgr.override_metered(&id).await;
                    mgr.show_waiting(&id, DownloadState::Paused).await;
                    mgr.spawn_download_runner(id, restart_from_zero);
                    started += 1;
                }
            }
            Ok(started)
        })
    }

    fn cancel(&self, id: String, req: CancelRequest) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            if req.delete_partial && mgr.deletable_files(&id).await?.is_none() {
                return Err(dm_ipc::caller::outside_root_error());
            }
            let busy = mgr.stop_run(&id, Duration::from_secs(3)).await;
            mgr.forget_tries(&id);
            // The run that just ended may have moved the download, so the paths are checked again.
            let partial = if req.delete_partial {
                mgr.deletable_files(&id).await?
            } else {
                None
            };
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            // A complete file would lose its owner, and nothing could delete it any more.
            if detail.summary.state == DownloadState::Completed {
                return Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    "the download is already complete",
                ));
            }

            mgr.scrub_ephemeral(&id);
            if let Some(files) = &partial {
                mgr.remove_staged_partials(&id, &files.dest_dir, &files.filename)
                    .await;
            }
            mgr.end_protocol(&id).await;
            if let Some(tp) = partial.and_then(|files| files.temp_path) {
                let _ = std::fs::remove_file(tp);
            }
            // A cancelled stream cannot be resumed, so its segments go either way.
            if dm_ipc::caller::jail_stored_path(Path::new(&detail.summary.dest_dir)).is_ok() {
                mgr.discard_stream(&id, Path::new(&detail.summary.dest_dir), busy)
                    .await;
            }
            mgr.store
                .update_state(&id, DownloadState::Cancelled, false, None, None)
                .await
                .map_err(db_to_api_error)?;
            mgr.release_metered([id.as_str()]).await;
            mgr.emit_state_change(&id, detail.summary.state, DownloadState::Cancelled);
            Ok(())
        })
    }

    fn delete_download(
        &self,
        id: String,
        removal: FileRemoval,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.remove_download(&id, removal).await })
    }

    #[allow(clippy::too_many_lines)]
    fn refresh(
        &self,
        id: String,
        req: RefreshRequest,
    ) -> BoxFuture<'_, Result<RefreshResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let scheme = mgr
                .store
                .get_download_scheme(&id)
                .await
                .map_err(db_to_api_error)?;
            if scheme.is_some_and(|s| {
                s == streams::STREAM_SCHEME || ResumeKind::from_scheme(&s).is_some()
            }) {
                return Err(ApiError::conflict(
                    ErrorCode::Conflict,
                    "only http and https downloads can be refreshed",
                ));
            }
            let (detail, mut eph) = mgr.job_snapshot(&id).await.map_err(db_to_api_error)?;
            let remote_caller = dm_ipc::caller::is_remote();
            if remote_caller {
                // A new URL receives the job's requests, so it gets nothing the local user
                // supplied and may only write inside the jail.
                dm_ipc::caller::jail_stored_path(Path::new(&detail.summary.dest_dir))?;
                // Absolute, so the pin means the checked folder after a restart elsewhere too.
                let folder = std::path::absolute(&detail.summary.dest_dir)
                    .map_err(|_| dm_ipc::caller::outside_root_error())?;
                eph = remote_refresh_config(
                    &eph,
                    req.headers.clone(),
                    folder,
                    detail.summary.filename.clone(),
                );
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
                .job_transport(&eph)
                .fetch_refresh_block0(
                    ProbeRequest {
                        url: req.new_url.clone(),
                        referrer_url: req
                            .referrer_url
                            .clone()
                            .or_else(|| detail.referrer_url.clone().filter(|_| !remote_caller)),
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

            // The store keeps the old referrer when given none; a remote refresh removes it.
            let referrer = req
                .referrer_url
                .clone()
                .or_else(|| remote_caller.then(String::new));
            let mut persisted = Vec::new();
            if remote_caller {
                persisted.push((format!("dl_private:{id}"), "false".to_owned()));
                if let Some(dir) = &eph.explicit_dest_dir {
                    persisted.push((
                        format!("{FOLDER_KEY}:{id}"),
                        dir.to_string_lossy().into_owned(),
                    ));
                }
                // The new address decides the size, so the folder is the remote caller's choice.
                persisted.push((
                    format!("{}:{id}", after_download::OVERFLOW_KEY),
                    mgr.caller_overflow().unwrap_or_default(),
                ));
            }
            eph.headers = merged_headers;
            // Its own task: a caller that disconnects now must not leave half of the change behind.
            let (task_mgr, task_id, new_url) = (Arc::clone(&mgr), id.clone(), req.new_url.clone());
            tokio::spawn(async move {
                if restart_from_zero {
                    task_mgr.store.reset_progress_for_restart(&task_id).await?;
                }
                task_mgr
                    .commit_refresh(&task_id, &new_url, referrer.as_deref(), eph, persisted)
                    .await?;
                task_mgr.spawn_download_runner(task_id, restart_from_zero);
                Ok::<(), DbError>(())
            })
            .await
            .map_err(|_| ApiError::internal("refresh did not finish"))?
            .map_err(db_to_api_error)?;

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
            if req.move_file {
                return mgr.place(&id, &req.new_path).await;
            }
            let detail = mgr.store.get_download(&id).await.map_err(db_to_api_error)?;
            let mut req = req;
            // Remote callers: the target must be a canonical regular file under the jail root.
            req.new_path = dm_ipc::caller::jail_required_path(&req.new_path)?;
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
            if !req.verify_blake3 && !mgr.failed_after_completion(&id).await {
                // It may be another file, so an earlier signature result says nothing about it.
                let _ = mgr
                    .store
                    .delete_setting(&format!("{}:{id}", after_download::SIGNATURE_KEY))
                    .await;
            }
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

            let signature = if req.check_signature || req.signature_path.is_some() {
                Some(
                    mgr.verify_signature(&detail, path, &blake3_hex, &req)
                        .await?,
                )
            } else {
                None
            };

            Ok(VerifyResponse {
                matched,
                algo,
                computed_hex,
                blake3_hex,
                signature,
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
            let mut found = mgr
                .store
                .search_history(&query, presence, limit, offset)
                .await
                .map_err(db_to_api_error)?;
            mgr.add_reasons(&mut found.items);
            Ok(found)
        })
    }

    fn get_settings(&self) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        let view = self.0.current_settings();
        Box::pin(async move { Ok(watching::shown(view)) })
    }

    fn update_settings(
        &self,
        patch: SettingsPatch,
    ) -> BoxFuture<'_, Result<SettingsView, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut patch = patch;
            if let Some(dir) = patch.default_dest_dir.as_deref() {
                patch.default_dest_dir = dm_ipc::caller::jail_optional_dir(Some(dir))?;
            }
            if let Some(Some(dir)) = patch.overflow_dir.as_ref() {
                patch.overflow_dir = Some(checked_overflow_dir(dir)?);
            }
            if let Some(Some(dir)) = patch.watch_dir.as_ref() {
                patch.watch_dir = Some(watching::checked(dir)?);
            } else if patch.watch_dir.is_some() && dm_ipc::caller::is_remote() {
                patch.watch_dir = None;
            }
            let queues = patch.queues.map(queues::checked).transpose()?;
            let updated = {
                let mut now = mgr
                    .settings
                    .write()
                    .map_err(|_| ApiError::internal("settings lock poisoned"))?;
                let mut g = now.clone();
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
                if let Some(v) = patch.pause_on_metered {
                    g.pause_on_metered = v;
                }
                if let Some(v) = patch.keep_awake {
                    g.keep_awake = v;
                }
                if let Some(v) = patch.overflow_dir {
                    g.overflow_dir = v;
                }
                if let Some(registry) = &queues {
                    g.queues = queues::named(registry);
                }
                if let Some(v) = patch.watch_dir {
                    g.watch_dir = v;
                }
                watching::refuse_download_folder(&g)?;
                *now = g.clone();
                g
            };
            let json =
                serde_json::to_string(&updated).map_err(|e| ApiError::internal(e.to_string()))?;
            mgr.store
                .set_setting(SETTINGS_DB_KEY, json)
                .await
                .map_err(db_to_api_error)?;
            mgr.refresh_speed_limit();
            mgr.metered.wake();
            if let Some(registry) = queues {
                mgr.queues.set(registry);
            }
            mgr.watch_wake.notify_one();
            mgr.awake_wake.notify_one();
            mgr.drain_queue();
            debug!("updated daemon global settings");
            Ok(watching::shown(updated))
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
            rule.target_dir = dm_ipc::caller::jail_required_path(&rule.target_dir)?;
            validate_rule_spec(&rule, &mgr.current_settings().default_dest_dir)?;
            let id = mgr
                .store
                .insert_rule(rule.clone())
                .await
                .map_err(db_to_api_error)?;
            rule.id = Some(id);
            Ok(rule)
        })
    }

    fn update_rule(
        &self,
        id: String,
        mut rule: RoutingRuleSpec,
    ) -> BoxFuture<'_, Result<RoutingRuleSpec, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            rule.target_dir = dm_ipc::caller::jail_required_path(&rule.target_dir)?;
            validate_rule_spec(&rule, &mgr.current_settings().default_dest_dir)?;
            rule.id = Some(id.clone());
            let updated = mgr
                .store
                .update_rule(&id, rule.clone())
                .await
                .map_err(db_to_api_error)?;
            if !updated {
                return Err(ApiError::not_found(format!("rule `{id}` not found")));
            }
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

    fn test_rule(&self, req: RuleTestRequest) -> BoxFuture<'_, Result<RuleTestResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let settings = mgr.current_settings();
            let default_dir = PathBuf::from(&settings.default_dest_dir);
            let mut rules = mgr.store.list_rules().await.map_err(db_to_api_error)?;
            if let Some(candidate) = req.candidate_rule {
                let mut preview_candidate = candidate;
                preview_candidate.id = preview_candidate
                    .id
                    .or_else(|| Some("__candidate__".to_owned()));
                preview_candidate.enabled = true;
                rules.insert(0, preview_candidate);
            }
            let raw_name = req
                .filename
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| filename_from_url(&req.url).as_deref().map(|_| ""))
                .unwrap_or("download.bin");
            let url_fallback = filename_from_url(&req.url);
            let effective_name = if raw_name.is_empty() {
                url_fallback.as_deref().unwrap_or("download.bin")
            } else {
                raw_name
            };

            let router = match RuleRouter::new(default_dir.clone(), "General", rules.clone()) {
                Ok(r) => r,
                Err(err) => {
                    return Ok(RuleTestResponse {
                        matched: false,
                        rule_id: None,
                        rule_name: None,
                        resolved_dest_dir: settings.default_dest_dir,
                        resolved_filename: effective_name.to_owned(),
                        category: "General".to_owned(),
                        priority_mode: PriorityMode::NormalSegmented,
                        validation_error: Some(err.to_string()),
                    });
                }
            };

            let today = current_date_iso();
            match router.route(&RouteInput {
                url: &req.url,
                raw_filename: effective_name,
                content_type: req.mime.as_deref(),
                total_bytes: req.size_bytes,
                date_iso: &today,
                explicit_dest_dir: None,
                requested_priority: None,
            }) {
                Ok(decision) => {
                    let rule_name = decision.matched_rule_id.as_deref().and_then(|rid| {
                        rules
                            .iter()
                            .find(|r| r.id.as_deref() == Some(rid))
                            .map(|r| r.name.clone())
                    });
                    Ok(RuleTestResponse {
                        matched: decision.matched_rule_id.is_some(),
                        rule_id: decision.matched_rule_id,
                        rule_name,
                        resolved_dest_dir: decision.dest.dest_dir().to_string_lossy().into_owned(),
                        resolved_filename: decision
                            .dest
                            .relative_path()
                            .to_string_lossy()
                            .into_owned(),
                        category: decision.category,
                        priority_mode: decision.priority_mode,
                        validation_error: None,
                    })
                }
                Err(err) => Ok(RuleTestResponse {
                    matched: false,
                    rule_id: None,
                    rule_name: None,
                    resolved_dest_dir: settings.default_dest_dir,
                    resolved_filename: effective_name.to_owned(),
                    category: "General".to_owned(),
                    priority_mode: PriorityMode::NormalSegmented,
                    validation_error: Some(err.to_string()),
                }),
            }
        })
    }

    fn get_schedule(&self) -> BoxFuture<'_, Result<ScheduleConfig, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let cfg = mgr
                .governor
                .lock()
                .map_err(|_| ApiError::internal("governor lock poisoned"))?
                .schedule()
                .clone();
            Ok(cfg)
        })
    }

    fn update_schedule(
        &self,
        schedule: ScheduleConfig,
    ) -> BoxFuture<'_, Result<ScheduleConfig, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let saved = {
                let mut g = mgr
                    .governor
                    .lock()
                    .map_err(|_| ApiError::internal("governor lock poisoned"))?;
                g.set_schedule(schedule);
                g.schedule().clone()
            };
            mgr.refresh_speed_limit();
            let json =
                serde_json::to_string(&saved).map_err(|e| ApiError::internal(e.to_string()))?;
            mgr.store
                .set_setting(SCHEDULE_DB_KEY, json)
                .await
                .map_err(db_to_api_error)?;
            Ok(saved)
        })
    }

    fn list_sidecars(
        &self,
    ) -> BoxFuture<'_, Result<Vec<dm_protocol::v1::SidecarStatusDto>, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        Box::pin(async move { pp.list_sidecars() })
    }

    fn install_sidecar(
        &self,
        name: String,
        req: dm_protocol::v1::SidecarInstallRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SidecarStatusDto, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        let cancel = self.0.shutdown_token.child_token();
        Box::pin(async move { pp.install_sidecar(&name, req, cancel).await })
    }

    fn approve_sidecar_path(
        &self,
        name: String,
        req: dm_protocol::v1::SidecarApprovePathRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SidecarStatusDto, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        let cancel = self.0.shutdown_token.child_token();
        Box::pin(async move { pp.approve_sidecar_path(&name, &req, cancel).await })
    }

    fn remove_sidecar(&self, name: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        Box::pin(async move { pp.remove_sidecar(&name) })
    }

    fn check_sidecar_update(
        &self,
        name: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SidecarUpdateDto, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        let cancel = self.0.shutdown_token.child_token();
        Box::pin(async move { pp.check_sidecar_update(&name, cancel).await })
    }

    fn rollback_sidecar(
        &self,
        name: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SidecarStatusDto, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        Box::pin(async move { pp.rollback_sidecar(&name).await })
    }

    fn inspect_media(
        &self,
        req: dm_protocol::v1::MediaInspectRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::MediaInspectResponse, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        let cancel = self.0.shutdown_token.child_token();
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote() {
                req.allow_private_network = false;
            }
            pp.inspect_media(req, cancel).await
        })
    }

    #[allow(clippy::too_many_lines)]
    fn enqueue_media(
        &self,
        req: dm_protocol::v1::MediaEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote()
                && req
                    .dest_dir
                    .as_deref()
                    .is_some_and(|d| d.contains(['%', '$']))
            {
                return Err(dm_ipc::caller::outside_root_error());
            }
            req.dest_dir = dm_ipc::caller::jail_optional_dir(req.dest_dir.as_deref())?;
            mgr.refuse_watched(req.dest_dir.as_deref())?;
            dm_ipc::caller::check_remote_file_name(req.filename.as_deref())?;
            if dm_ipc::caller::is_remote() || !req.allow_private_network {
                // Refused now and not only when it runs: `GuardProxy` checks this address again,
                // and every other one that `yt-dlp` asks for.
                let url = validate_request_url(&req.url, false).map_err(net_to_api_error)?;
                let host = url.host_str().unwrap_or_default();
                let port = url.port_or_known_default().unwrap_or(443);
                let resolver = mgr.transport.resolver();
                dm_net::dns::resolve_and_validate(&*resolver, host, port, false)
                    .await
                    .map_err(net_to_api_error)?;
            }
            let settings = mgr.current_settings();
            let options = mgr
                .postproc
                .validate_media_enqueue(&req, &settings.default_dest_dir)?;
            let dest_dir = req
                .dest_dir
                .as_deref()
                .unwrap_or(&settings.default_dest_dir)
                .to_owned();
            let parsed = url::Url::parse(&req.url).ok();
            // `yt-dlp` chooses the name. This one is shown until it has.
            let title = req.source_title.as_deref().map(str::trim);
            // A title such as "???" has nothing that a file name may hold.
            let name = title.map(title_as_name).filter(|name| !name.is_empty());
            let filename = req.filename.clone().or(name).unwrap_or_else(|| {
                let host = parsed.as_ref().and_then(url::Url::host_str);
                format!("Video from {}", host.unwrap_or("a page"))
            });
            let scheme = parsed.map_or_else(|| "https".to_owned(), |u| u.scheme().to_owned());
            // Checked now, so that a bad request is refused; the runner builds them again.
            drop(options);
            let on_hold = std::mem::take(&mut req.start_paused);
            let state = if on_hold {
                DownloadState::Paused
            } else {
                DownloadState::Running
            };
            // The runner finds the request here, now and when a paused job is resumed. It holds
            // no header and no credential.
            let id = uuid::Uuid::now_v7().to_string();
            req.dest_dir = Some(dest_dir.clone());
            let request =
                serde_json::to_string(&req).map_err(|e| ApiError::internal(e.to_string()))?;
            mgr.store
                .set_setting(&format!("{MEDIA_DB_KEY}:{id}"), request)
                .await
                .map_err(db_to_api_error)?;
            mgr.store
                .insert_download(NewDownloadRecord {
                    id: Some(id.clone()),
                    state,
                    scheme,
                    original_url: req.url.clone(),
                    referrer_url: None,
                    source_title: req.source_title.clone(),
                    filename,
                    dest_dir,
                    final_path: None,
                    temp_path: None,
                    total_bytes: None,
                    priority_mode: dm_protocol::v1::PriorityMode::Sequential,
                    expected_checksum: None,
                    category: "Video".to_owned(),
                    tags: std::iter::once("media".to_owned())
                        .chain(req.tags.iter().cloned())
                        .collect(),
                    notes: String::new(),
                })
                .await
                .map_err(db_to_api_error)?;
            if !on_hold {
                // Registered like every other download, so that pause, cancel, delete and shutdown
                // stop the program and remove its private folder.
                mgr.start_runner_now(id.clone(), false);
                // The row starts as running, so nothing else would tell the windows about it.
                mgr.emit_state_change(&id, DownloadState::Queued, DownloadState::Running);
            }
            Ok(EnqueueResponse {
                id,
                state,
                dedup_warning: None,
            })
        })
    }

    fn inspect_stream(
        &self,
        req: dm_protocol::v1::StreamInspectRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::StreamInspectResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote() {
                req.allow_private_network = false;
                if req.proxy.is_some() {
                    return Err(remote_proxy_error());
                }
            }
            mgr.inspect_stream_request(req).await
        })
    }

    fn enqueue_stream(
        &self,
        req: dm_protocol::v1::StreamEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.enqueue_stream_request(confine_remote_stream(req)?)
                .await
        })
    }

    fn extract_download(
        &self,
        id: String,
        req: dm_protocol::v1::ExtractDownloadRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::ExtractDownloadResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.refuse_failed_signature(&id).await?;
            if let Some(recipe) = req.media {
                return mgr.work_on_media(&id, recipe).await;
            }
            if req.background {
                return mgr.extract_in_background(&id, req).await;
            }
            mgr.postproc
                .extract_download(&mgr.store, Some(&mgr.verifier), &id, req)
                .await
        })
    }

    fn preview_download(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PreviewDownloadResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.refuse_failed_signature(&id).await?;
            mgr.postproc.preview_download(&mgr.store, &id).await
        })
    }

    fn get_postproc_settings(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PostProcSettingsView, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        Box::pin(async move { Ok(pp.settings_view()) })
    }

    fn update_postproc_settings(
        &self,
        settings: dm_protocol::v1::PostProcSettingsDto,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PostProcSettingsView, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.postproc.update_settings(&mgr.store, settings).await })
    }

    fn vault_set(
        &self,
        kind: String,
        req: dm_protocol::v1::VaultWriteRequest,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.postproc.vault_set(&kind, &req)?;
            mgr.secrets_changed().await
        })
    }

    fn vault_delete(
        &self,
        kind: String,
        label: Option<String>,
    ) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.postproc.vault_delete(&kind, label.as_deref())?;
            mgr.secrets_changed().await
        })
    }

    fn set_power_action(
        &self,
        req: dm_protocol::v1::PowerActionRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PowerActionResponse, ApiError>> {
        let pp = Arc::clone(&self.0.postproc);
        Box::pin(async move { Ok(pp.set_power_action(&req)) })
    }

    #[cfg(feature = "plugins")]
    fn plugin_list(&self) -> BoxFuture<'_, Result<dm_protocol::v1::PluginListResponse, ApiError>> {
        let service = self.0.plugins.get().cloned();
        Box::pin(async move { plugins_ready(service)?.list().await })
    }

    #[cfg(feature = "plugins")]
    fn plugin_install(
        &self,
        req: dm_protocol::v1::PluginInstallRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PluginInstallResponse, ApiError>> {
        let service = self.0.plugins.get().cloned();
        Box::pin(async move { plugins_ready(service)?.install(req).await })
    }

    #[cfg(feature = "plugins")]
    fn plugin_set_enabled(
        &self,
        id: String,
        enabled: bool,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PluginView, ApiError>> {
        let service = self.0.plugins.get().cloned();
        Box::pin(async move { plugins_ready(service)?.set_enabled(id, enabled).await })
    }

    #[cfg(feature = "plugins")]
    fn plugin_extract(
        &self,
        id: String,
        url: String,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::PluginExtractResponse, ApiError>> {
        let service = self.0.plugins.get().cloned();
        Box::pin(async move { plugins_ready(service)?.extract(id, &url).await })
    }

    #[cfg(feature = "plugins")]
    fn plugin_remove(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let service = self.0.plugins.get().cloned();
        Box::pin(async move { plugins_ready(service)?.remove(id).await })
    }

    fn enqueue_metalink(
        &self,
        req: dm_protocol::v1::MetalinkEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote() {
                req.allow_private_network = false;
            }
            req.dest_dir = dm_ipc::caller::jail_optional_dir(req.dest_dir.as_deref())?;
            mgr.refuse_watched(req.dest_dir.as_deref())?;
            let resp = mgr
                .protocols
                .enqueue_metalink(&mgr.store, req, mgr.shutdown_token.child_token())
                .await?;
            mgr.spawn_download_runner(resp.id.clone(), false);
            Ok(resp)
        })
    }

    fn enqueue_torrent(
        &self,
        req: dm_protocol::v1::TorrentEnqueueRequest,
    ) -> BoxFuture<'_, Result<EnqueueResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let mut req = req;
            if dm_ipc::caller::is_remote() {
                req.allow_private_network = false;
                req.allow_lan_peers = false;
            }
            req.dest_dir = dm_ipc::caller::jail_optional_dir(req.dest_dir.as_deref())?;
            let ratio = torrents::checked_ratio(req.seed_ratio)?;
            let resp = mgr
                .protocols
                .enqueue_torrent(&mgr.store, req, |folder| mgr.is_watched(folder))
                .await?;
            if ratio > 0.0 {
                mgr.set_share_ratio(&resp.id, ratio).await?;
            }
            mgr.spawn_download_runner(resp.id.clone(), false);
            Ok(resp)
        })
    }

    fn approve_sftp_host_key(
        &self,
        req: dm_protocol::v1::SftpApproveHostKeyRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SftpApproveHostKeyResponse, ApiError>> {
        let prot = Arc::clone(&self.0.protocols);
        Box::pin(async move { prot.approve_sftp_host_key(&req) })
    }

    fn get_network_settings(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::NetworkSettingsDto, ApiError>> {
        let prot = Arc::clone(&self.0.protocols);
        Box::pin(async move { Ok(prot.current_settings()) })
    }

    fn update_network_settings(
        &self,
        settings: dm_protocol::v1::NetworkSettingsDto,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::NetworkSettingsDto, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let saved = mgr.protocols.update_settings(&mgr.store, settings).await?;
            mgr.interrupt_sharing();
            Ok(saved)
        })
    }

    fn list_network_interfaces(
        &self,
    ) -> BoxFuture<'_, Result<Vec<dm_protocol::v1::NetworkInterfaceDto>, ApiError>> {
        let prot = Arc::clone(&self.0.protocols);
        Box::pin(async move { prot.list_interfaces() })
    }

    fn remote_key_insert(&self, rec: RemoteKeyRecord) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.store
                .insert_remote_key(dm_db::RemoteKeyRow {
                    id8: rec.id8,
                    label: rec.label,
                    scope: rec.scope.as_str().to_owned(),
                    phc: rec.phc,
                    created_at: rec.created_at,
                    last_used_at: None,
                    revoked_at: None,
                })
                .await
                .map_err(db_to_api_error)
        })
    }

    fn remote_key_list(&self) -> BoxFuture<'_, Result<Vec<RemoteKeyRecord>, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            let rows = mgr
                .store
                .list_remote_keys()
                .await
                .map_err(db_to_api_error)?;
            Ok(rows.into_iter().filter_map(remote_row_to_record).collect())
        })
    }

    fn remote_key_revoke(&self, id8: String) -> BoxFuture<'_, Result<bool, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.store
                .revoke_remote_key(&id8, now_epoch_ms())
                .await
                .map_err(db_to_api_error)
        })
    }

    fn remote_key_lookup(
        &self,
        id8: String,
    ) -> BoxFuture<'_, Result<Option<RemoteKeyRecord>, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            Ok(mgr
                .store
                .get_remote_key(&id8)
                .await
                .map_err(db_to_api_error)?
                .and_then(remote_row_to_record))
        })
    }

    fn remote_key_touch(&self, id8: String, now_ms: i64) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move {
            mgr.store
                .touch_remote_key(&id8, now_ms)
                .await
                .map_err(db_to_api_error)
        })
    }

    fn list_remotes(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SavedRemoteListResponse, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.list_remotes().await })
    }

    fn add_remote(
        &self,
        req: dm_protocol::v1::SavedRemoteCreateRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SavedRemoteView, ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.add_remote(req).await })
    }

    fn delete_remote(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        let mgr = Arc::clone(&self.0);
        Box::pin(async move { mgr.delete_remote(id).await })
    }

    fn handoff(
        &self,
        id: String,
        req: dm_protocol::v1::HandoffRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::HandoffResponse, ApiError>> {
        Box::pin(async move {
            let accepted = self.0.send_handoff(&id, req).await?;
            // Only now, so that a failure leaves the download as it was. The partial file stays.
            let detail = self
                .0
                .store
                .get_download(&id)
                .await
                .map_err(db_to_api_error)?;
            if handoff::continues_locally(detail.summary.state) {
                self.pause(id).await?;
            }
            Ok(accepted)
        })
    }

    fn list_signing_keys(
        &self,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SigningKeyListResponse, ApiError>> {
        Box::pin(self.0.signing_keys())
    }

    fn add_signing_key(
        &self,
        req: dm_protocol::v1::SigningKeyCreateRequest,
    ) -> BoxFuture<'_, Result<dm_protocol::v1::SigningKeyView, ApiError>> {
        Box::pin(self.0.approve_signing_key(req))
    }

    fn delete_signing_key(&self, id: String) -> BoxFuture<'_, Result<(), ApiError>> {
        Box::pin(async move { self.0.remove_signing_key(&id).await })
    }

    fn download_receipt(
        &self,
        id: String,
    ) -> BoxFuture<'_, Result<dm_protocol::receipt::Receipt, ApiError>> {
        Box::pin(async move { self.0.receipt(&id).await })
    }

    fn subscribe_events(&self) -> broadcast::Receiver<DownloadEvent> {
        self.0.events_tx.subscribe()
    }
}

/// The overflow folder to store, `None` for an empty text. It must exist now, but it may be missing
/// later: an unplugged drive is ignored then, and its path is never created.
fn checked_overflow_dir(raw: &str) -> Result<Option<String>, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    let dir = dm_ipc::caller::jail_required_path(raw)?;
    let path = Path::new(&dir);
    if !path.is_absolute() || !path.is_dir() {
        return Err(ApiError::bad_request(
            ErrorCode::InvalidUrl,
            "the overflow folder must be an existing folder with an absolute path",
        ));
    }
    Ok(Some(dir))
}

/// A proxy endpoint may be a private address, so a remote-chosen one would reach the daemon's own
/// network.
fn remote_proxy_error() -> ApiError {
    ApiError::bad_request(
        ErrorCode::SsrfBlocked,
        "a proxy cannot be set by a remote caller",
    )
}

fn validate_rule_spec(rule: &RoutingRuleSpec, default_dest_dir: &str) -> Result<(), ApiError> {
    if rule.name.trim().is_empty() {
        return Err(ApiError::bad_request(
            ErrorCode::Conflict,
            "rule name must not be empty",
        ));
    }
    if let (Some(min_b), Some(max_b)) = (rule.min_size_bytes, rule.max_size_bytes)
        && min_b > max_b
    {
        return Err(ApiError::bad_request(
            ErrorCode::Conflict,
            "min_size_bytes must not exceed max_size_bytes",
        ));
    }
    RuleRouter::new(
        PathBuf::from(default_dest_dir),
        "General",
        vec![rule.clone()],
    )
    .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;
    Ok(())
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
        NetError::AuthExpired { .. } | NetError::LoginNeeded { .. } => StatusCode::UNAUTHORIZED,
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
        StorageError::AlreadyExists
        | StorageError::CorruptedBlock { .. }
        | StorageError::ChecksumMismatch { .. } => StatusCode::CONFLICT,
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

type LiveProgressMap = Arc<Mutex<HashMap<u32, (u64, Instant, f64, Option<Instant>)>>>;
type SegBoundsMap = Arc<Mutex<HashMap<u32, Arc<Mutex<(u64, u64)>>>>>;

/// The segments as they are now, for the eye. A stored cursor stops at the last whole block of
/// 1 MiB, so slow connections would show `0` for up to a minute.
fn live_segments(stored: &[SegmentCheckpoint], live: &LiveProgressMap) -> Vec<SegmentProgress> {
    let live = live.lock().unwrap_or_else(PoisonError::into_inner);
    stored
        .iter()
        .map(|s| {
            let (cursor, bps) = live
                .get(&s.segment_id)
                .map_or((0, 0.0), |&(cursor, _, bps, _)| (cursor, bps));
            // The end moves when the segment is split.
            let cursor = cursor.min(s.end_offset).max(s.verified_cursor);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let bps = if cursor < s.end_offset { bps as u64 } else { 0 };
            SegmentProgress {
                id: s.segment_id,
                start: s.start_offset,
                end: s.end_offset,
                cursor,
                bps,
            }
        })
        .collect()
}

struct SegmentWorkerCtx {
    transport: Arc<SecureHttpTransport>,
    meter: Arc<TransferMeter>,
    storage: Arc<CoalescedPositionedStorage>,
    store: Arc<SqliteStore>,
    events_tx: broadcast::Sender<DownloadEvent>,
    handle: dm_core::traits::PreparedFileHandle,
    shared_plan: Arc<Mutex<SegmentPlan>>,
    bounds: Arc<Mutex<(u64, u64)>>,
    bytes_since_checkpoint: Arc<AtomicU64>,
    last_checkpoint_at: Arc<Mutex<Instant>>,
    checkpoint_in_flight: Arc<AtomicBool>,
    streamed_total: Arc<AtomicU64>,
    live_progress: LiveProgressMap,
    peer_bps_bits: Arc<AtomicU64>,
    preview_notify: Arc<tokio::sync::Notify>,
    epoch_origin: Instant,
    dl_id: String,
    url: String,
    referrer: Option<String>,
    headers: BTreeMap<String, Redacted<String>>,
    proxy: Option<ProxySpec>,
    allow_private: bool,
    http3_mode: Http3Mode,
    if_range: Option<String>,
    total_bytes: u64,
    progress_seq: Arc<AtomicU64>,
    speeds: Speeds,
    active_protocols: Arc<Mutex<HashMap<String, ProtocolKind>>>,
    seg_id: u32,
    seg_start: u64,
    range_start: u64,
    coalescer_id: u32,
    is_hedge: bool,
    worker_cancel: CancellationToken,
    seg_cancel: CancellationToken,
}

/// The speed of the last seconds, over all connections. The first second has only an average.
fn speed_now(meter: &TransferMeter, streamed: u64, since: Instant) -> u64 {
    let measured = meter.read().speed_bps;
    if measured > 0 {
        return measured;
    }
    let ms = u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX);
    streamed.saturating_mul(1000) / ms.max(1)
}

#[allow(clippy::too_many_lines)]
fn spawn_segment_worker(
    join_set: &mut tokio::task::JoinSet<Result<(u32, bool), WorkerError>>,
    ctx: SegmentWorkerCtx,
) {
    join_set.spawn(async move {
        let range_start = ctx.range_start;
        let initial_end = ctx.bounds.lock().map_or(range_start, |g| g.1);
        if range_start >= initial_end {
            return Ok((ctx.seg_id, ctx.is_hedge));
        }
        let range_end_inclusive = initial_end - 1;
        let asked = Instant::now();
        let mut stream = ctx
            .transport
            .open_range_stream_with_cancel(
                RangeRequest {
                    url: ctx.url,
                    referrer_url: ctx.referrer,
                    headers: ctx.headers,
                    proxy: ctx.proxy,
                    allow_private_network: ctx.allow_private,
                    http3_mode: ctx.http3_mode,
                    range: Some((range_start, range_end_inclusive)),
                    if_range: ctx.if_range,
                },
                ctx.worker_cancel.clone(),
            )
            .await?;

        ctx.meter.latency(asked.elapsed());

        // If server ignored Range on a non-zero offset resume and replied 200 OK, abort safely!
        if range_start > 0 && stream.status_code() == 200 {
            return Err(WorkerError::Net(NetError::HttpStatus { status: 412 }));
        }

        let mut cursor = range_start;
        let protocol = stream.negotiated_protocol();
        if let Ok(mut pm) = ctx.active_protocols.lock() {
            pm.insert(ctx.dl_id.clone(), protocol);
        }
        let worker_start = Instant::now();
        let mut worker_written: u64 = 0;

        loop {
            let cur_end = ctx.bounds.lock().map_or(initial_end, |g| g.1);
            if cursor >= cur_end {
                break;
            }
            if ctx.worker_cancel.is_cancelled() {
                return Err(WorkerError::Net(NetError::Cancelled));
            }
            let asked = Instant::now();
            let chunk_opt = tokio::select! {
                res = stream.next_chunk() => res,
                () = ctx.worker_cancel.cancelled() => return Err(WorkerError::Net(NetError::Cancelled)),
            };
            let Some(chunk_res) = chunk_opt else {
                break;
            };
            let mut chunk = chunk_res?;
            if chunk.is_empty() {
                continue;
            }
            let mut work = Work {
                bytes: chunk.len() as u64,
                network: asked.elapsed(),
                ..Work::default()
            };
            // Before the bytes are claimed, so that a cancelled wait loses nothing.
            work.limit = ctx
                .worker_cancel
                .run_until_cancelled(ctx.transport.pacer().take(chunk.len()))
                .await
                .ok_or(WorkerError::Net(NetError::Cancelled))?;

            // Atomically claim bytes against `(claimed_cursor, end_offset)` so
            // coordinator dynamic splits NEVER drop or corrupt a byte!
            let claim = {
                let Ok(mut b) = ctx.bounds.lock() else {
                    return Err(WorkerError::Net(NetError::Cancelled));
                };
                if cursor >= b.1 {
                    None
                } else {
                    let max_take = b.1 - cursor;
                    let take = max_take.min(chunk.len() as u64);
                    let skip_prefix = if cursor < b.0 {
                        (b.0 - cursor).min(take)
                    } else {
                        0
                    };
                    let write_at = cursor + skip_prefix;
                    let next_cur = cursor + take;
                    b.0 = b.0.max(next_cur);
                    Some((skip_prefix, take, write_at, next_cur, b.1))
                }
            };

            let Some((skip_prefix, take, write_at, next_cur, cur_end_after)) = claim else {
                break;
            };
            let take_usize = usize::try_from(take).unwrap_or(chunk.len());
            let skip_usize = usize::try_from(skip_prefix).unwrap_or(0);
            if take_usize > skip_usize {
                chunk = chunk.slice(skip_usize..take_usize);
                let write_len = chunk.len() as u64;
                let writing = Instant::now();
                ctx.storage
                    .write_chunk(&ctx.handle, ctx.coalescer_id, write_at, chunk)
                    .await?;
                work.disk = writing.elapsed();
                ctx.streamed_total.fetch_add(write_len, Ordering::Relaxed);
                worker_written = worker_written.saturating_add(write_len);
            }
            cursor = next_cur;
            ctx.meter.record(work);

            let elapsed_ms = worker_start.elapsed().as_millis().max(1);
            let bps = worker_written
                .saturating_mul(1000)
                .checked_div(u64::try_from(elapsed_ms).unwrap_or(1))
                .unwrap_or(0);
            #[allow(clippy::cast_precision_loss)]
            let bps_f = bps as f64;
            if !ctx.is_hedge {
                let prev = f64::from_bits(ctx.peer_bps_bits.load(Ordering::Relaxed));
                if bps_f > prev {
                    ctx.peer_bps_bits.store(bps_f.to_bits(), Ordering::Relaxed);
                }
                if let Ok(mut lp) = ctx.live_progress.lock() {
                    let prev_stall = lp.get(&ctx.seg_id).and_then(|e| e.3);
                    lp.insert(ctx.seg_id, (cursor, Instant::now(), bps_f, prev_stall));
                }
            }

            // Advance SegmentPlan `verified_cursor` strictly at completed 1 MiB boundaries
            // or exact segment completion (matching `download_block_hashes` 1:1).
            let now_ms = u64::try_from(ctx.epoch_origin.elapsed().as_millis()).unwrap_or(0);
            let write_len_usize = usize::try_from(take.saturating_sub(skip_prefix)).unwrap_or(0);
            let (snapshot, media_preview_ready) = if let Ok(mut plan) = ctx.shared_plan.lock() {
                let mut ready = false;
                if write_len_usize > 0
                    && let Some(acc) =
                        plan.accept_bytes(ctx.seg_id, write_at, write_len_usize, bps, now_ms)
                {
                    ready = acc.media_preview_ready;
                } else {
                    let aligned = if cursor >= cur_end_after {
                        cur_end_after
                    } else {
                        (cursor / BLOCK_SIZE)
                            .saturating_mul(BLOCK_SIZE)
                            .max(ctx.seg_start)
                    };
                    plan.sync_live_cursor(ctx.seg_id, aligned);
                }
                (plan.to_checkpoints(), ready)
            } else {
                (Vec::new(), false)
            };

            if media_preview_ready {
                ctx.preview_notify.notify_one();
            }

            let acc = ctx
                .bytes_since_checkpoint
                .fetch_add(take.saturating_sub(skip_prefix), Ordering::AcqRel)
                + take.saturating_sub(skip_prefix);
            let time_due = ctx
                .last_checkpoint_at
                .lock()
                .is_ok_and(|t| t.elapsed() >= CHECKPOINT_TIME_INTERVAL);

            if (acc >= CHECKPOINT_BYTES_THRESHOLD || time_due)
                && ctx
                    .checkpoint_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                struct CheckpointGuard(Arc<AtomicBool>);
                impl Drop for CheckpointGuard {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _cp_guard = CheckpointGuard(Arc::clone(&ctx.checkpoint_in_flight));
                ctx.bytes_since_checkpoint.store(0, Ordering::Release);
                if let Ok(mut t) = ctx.last_checkpoint_at.lock() {
                    *t = Instant::now();
                }
                if let Ok(cvs) = ctx.storage.flush_and_sync(&ctx.handle).await {
                    let stored_bytes: u64 = snapshot
                        .iter()
                        .map(|s| s.verified_cursor.saturating_sub(s.start_offset))
                        .sum();
                    let _ = ctx
                        .store
                        .commit_checkpoint(&ctx.dl_id, stored_bytes, &snapshot, &cvs)
                        .await;
                    let segments = live_segments(&snapshot, &ctx.live_progress);
                    let here: u64 = segments
                        .iter()
                        .map(|s| s.cursor.saturating_sub(s.start))
                        .sum();
                    ctx.meter.set_position(here);
                    let streamed = ctx.streamed_total.load(Ordering::Relaxed);
                    let speed_bps = speed_now(&ctx.meter, streamed, ctx.epoch_origin);
                    let global_bps = ctx.speeds.report(&ctx.dl_id, speed_bps);
                    let seq = ctx.progress_seq.fetch_add(1, Ordering::Relaxed);
                    let _ = ctx.events_tx.send(DownloadEvent::ProgressBatch(
                        dm_protocol::v1::ProgressBatch {
                            seq,
                            ts_ms: now_epoch_ms(),
                            global_bps,
                            items: vec![DownloadProgressItem {
                                id: ctx.dl_id.clone(),
                                downloaded_bytes: here,
                                total_bytes: Some(ctx.total_bytes),
                                speed_bps,
                                eta_secs: ctx
                                    .total_bytes
                                    .saturating_sub(here)
                                    .checked_div(speed_bps),
                                active_workers: u8::try_from(snapshot.len()).unwrap_or(1),
                                protocol,
                                segments,
                            }],
                        },
                    ));
                }
            }
        }

        let final_end = ctx.bounds.lock().map_or(initial_end, |g| g.1);
        if cursor >= final_end {
            ctx.seg_cancel.cancel();
            Ok((ctx.seg_id, ctx.is_hedge))
        } else {
            Err(WorkerError::Net(NetError::Transport(format!(
                "segment {} truncated early at {cursor}/{final_end}",
                ctx.seg_id
            ))))
        }
    });
}

/// Compares two folders by location; a spelling difference alone is not a move.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
}

#[cfg(test)]
mod remote_refresh_tests {
    #[test]
    fn a_remote_refresh_carries_nothing_the_local_user_supplied() {
        let stored = super::EphemeralJobConfig {
            headers: std::collections::BTreeMap::from([(
                "Authorization".to_owned(),
                super::Redacted::new("secret".to_owned()),
            )]),
            proxy: None,
            allow_private_network: true,
            max_conns: Some(3),
            explicit_dest_dir: None,
            explicit_filename: None,
            allowed_hosts: None,
        };
        let out = super::remote_refresh_config(
            &stored,
            std::collections::BTreeMap::new(),
            "d".into(),
            "f".to_owned(),
        );
        assert!(out.headers.is_empty());
        assert!(out.proxy.is_none());
        assert!(!out.allow_private_network);
        assert_eq!(out.explicit_dest_dir, Some(std::path::PathBuf::from("d")));
        assert_eq!(out.explicit_filename.as_deref(), Some("f"));
        assert_eq!(out.max_conns, Some(3));
    }

    fn config(token: &str) -> super::EphemeralJobConfig {
        super::EphemeralJobConfig {
            headers: std::collections::BTreeMap::from([(
                "Authorization".to_owned(),
                super::Redacted::new(token.to_owned()),
            )]),
            proxy: None,
            allow_private_network: false,
            max_conns: None,
            explicit_dest_dir: None,
            explicit_filename: None,
            allowed_hosts: None,
        }
    }

    pub(super) async fn manager(root: &std::path::Path) -> std::sync::Arc<super::DownloadManager> {
        use std::sync::Arc;

        let (store, _) =
            super::SqliteStore::open(dm_db::DbConfig::new(root.join("t.db"))).expect("store");
        let transport =
            super::SecureHttpTransport::new(dm_net::TransportConfig::default()).expect("transport");
        Arc::new(
            super::DownloadManager::new(
                Arc::new(store),
                Arc::new(transport),
                Arc::new(super::CoalescedPositionedStorage::new()),
                root.join("dl"),
                root.join("sidecars"),
                root.join("config"),
                false,
                super::CancellationToken::new(),
            )
            .await,
        )
    }

    /// Answers every request with the same playlist and records the request lines.
    async fn serve_playlist(
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 2048];
                let n = socket.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..n]);
                let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
                log.lock().expect("log").push(path);
                let _ = socket
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            }
        });
        (format!("http://{address}"), seen)
    }

    /// Task 1.13: a remote job without room for twice its result is refused inside the root,
    /// before any segment is requested or any folder is created.
    #[tokio::test]
    async fn a_remote_stream_without_space_is_refused_before_its_segments() {
        // One playlist is both the master and, at 900 Tbit/s, far larger than any disk.
        const PLAYLIST: &str = "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXT-X-BITRATE:900000000000\n\
             #EXTINF:4,\nseg0.aac\n#EXT-X-ENDLIST\n";
        const MASTER: &str = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=900000000000000\n";
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("remote-root");
        std::fs::create_dir(&root).expect("root");
        let mgr = manager(dir.path()).await;
        let (media, media_seen) = serve_playlist(PLAYLIST).await;
        let master: &'static str = Box::leak(format!("{MASTER}{media}/v.m3u8\n").into_boxed_str());
        let (site, _) = serve_playlist(master).await;

        let request = dm_protocol::v1::StreamEnqueueRequest {
            url: format!("{site}/master.m3u8"),
            dest_dir: Some("films".to_owned()),
            filename: Some("a.mp4".to_owned()),
            allow_private_network: true,
            ..dm_protocol::v1::StreamEnqueueRequest::default()
        };
        let caller = dm_ipc::caller::RemoteCaller {
            dest_root: root.clone(),
        };
        let refused = dm_ipc::caller::scope(caller, async {
            let mut confined = super::confine_remote_stream(request).expect("inside the root");
            assert!(
                !confined.allow_private_network,
                "a remote caller never has it"
            );
            let folder = std::path::PathBuf::from(confined.dest_dir.as_deref().expect("folder"));
            assert!(folder.starts_with(root.canonicalize().expect("canonical root")));
            // Only because the test site is on the loopback address.
            confined.allow_private_network = true;
            Box::pin(mgr.enqueue_stream_request(confined)).await
        })
        .await
        .expect_err("no disk holds it");

        assert_eq!(
            refused.envelope.error.code,
            super::ErrorCode::InsufficientDiskSpace
        );
        let requested = media_seen.lock().expect("log").clone();
        assert_eq!(requested, ["/v.m3u8"], "no segment was requested");
        assert_eq!(std::fs::read_dir(&root).expect("root").count(), 0);
    }

    /// Four refreshers and four readers on one job: a reader must never see the URL of one
    /// refresh with the headers of another.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_url_is_only_ever_read_with_its_own_headers() {
        use std::sync::Arc;

        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let mgr = manager(root).await;
        let id = mgr
            .store
            .insert_download(super::NewDownloadRecord {
                id: None,
                state: super::DownloadState::Paused,
                scheme: "https".to_owned(),
                original_url: "https://example.com/start".to_owned(),
                referrer_url: None,
                source_title: None,
                filename: "f".to_owned(),
                dest_dir: root.to_string_lossy().into_owned(),
                final_path: None,
                temp_path: None,
                total_bytes: None,
                priority_mode: dm_protocol::v1::PriorityMode::default(),
                expected_checksum: None,
                category: "General".to_owned(),
                tags: Vec::new(),
                notes: String::new(),
            })
            .await
            .expect("insert");
        mgr.commit_refresh(&id, "https://example.com/0-0", None, config("0-0"), vec![])
            .await
            .expect("first commit");

        // The stored referrer is kept, replaced or removed exactly as the refresh says.
        for (given, stored) in [
            (Some("https://a.example/"), Some("https://a.example/")),
            (None, Some("https://a.example/")),
            (Some(""), None),
        ] {
            mgr.commit_refresh(&id, "https://example.com/0-0", given, config("0-0"), vec![])
                .await
                .expect("commit");
            let (detail, _) = mgr.job_snapshot(&id).await.expect("snapshot");
            assert_eq!(detail.referrer_url.as_deref(), stored);
        }

        let mut tasks = tokio::task::JoinSet::new();
        for writer in 1..=4 {
            let (mgr, id) = (Arc::clone(&mgr), id.clone());
            tasks.spawn(async move {
                for n in 0..50 {
                    let tag = format!("{writer}-{n}");
                    let url = format!("https://example.com/{tag}");
                    mgr.commit_refresh(&id, &url, None, config(&tag), vec![])
                        .await
                        .expect("commit");
                }
            });
        }
        for _ in 0..4 {
            let (mgr, id) = (Arc::clone(&mgr), id.clone());
            tasks.spawn(async move {
                for _ in 0..100 {
                    let (detail, eph) = mgr.job_snapshot(&id).await.expect("snapshot");
                    let token = eph.headers["Authorization"].clone().into_inner();
                    assert_eq!(
                        detail.summary.original_url,
                        format!("https://example.com/{token}")
                    );
                }
            });
        }
        while let Some(done) = tasks.join_next().await {
            done.expect("no torn read");
        }
    }
}

#[cfg(all(test, feature = "plugins"))]
mod plugin_metadata_tests {
    use super::completed_metadata;

    #[test]
    fn post_hook_metadata_is_empty_rather_than_invented_without_a_row() {
        let meta = completed_metadata(None, "a.bin".into(), 7, "b3".into());
        assert_eq!((meta.sha256.as_str(), meta.category.as_str()), ("", ""));
        assert_eq!((meta.filename.as_str(), meta.total_bytes), ("a.bin", 7));
    }
}
