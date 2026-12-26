#![forbid(unsafe_code)]

//! Headless download engine daemon (`downdeck-daemon`) composition root for
//! `Downdeck`.

pub mod diagnostics;
pub mod governor;
pub mod log_file;
pub mod metered;
pub mod orchestrator;
#[cfg(feature = "plugins")]
pub mod plugins_api;
pub mod postproc_api;
pub mod protocols_api;
pub mod recovery;
#[cfg(feature = "remote")]
pub mod remote_boot;
pub mod resume;
pub mod verify_receipt;
pub mod watch_folder;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dm_db::{DbConfig, SqliteStore};
use dm_ipc::{BearerToken, DaemonService, IpcEndpoint, IpcError, serve_ipc};
use dm_net::{SecureHttpTransport, TransportConfig};
use dm_platform::{AppDirs, AppMode, SingleInstanceLock};
use dm_storage::storage::CoalescedPositionedStorage;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

pub use governor::{
    ActiveRttSample, BandwidthGovernor, EffectiveLimit, LocalSlotTime, ScheduleClock,
    SystemSlotClock,
};
pub use orchestrator::{DaemonServiceAdapter, DownloadManager};
pub use recovery::StorageRecoveryHooks;

/// Hard graceful drain shutdown budget (`5 s`).
pub const GRACEFUL_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Configuration options for launching [`DaemonRuntime`].
#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub dirs: AppDirs,
    pub default_dest_dir: PathBuf,
    pub transport_config: TransportConfig,
    pub sqlite_synchronous_full: bool,
    /// Started with options that only the starter knows, so nobody else may start it again.
    pub started_by_hand: bool,
    /// Opt-in authenticated remote listener (feature `remote`; `None` = local IPC only).
    #[cfg(feature = "remote")]
    pub remote: Option<dm_ipc::remote::RemoteArgs>,
}

impl DaemonConfig {
    /// The folder inside the data of Downdeck.
    fn private_downloads_dir(dirs: &AppDirs) -> PathBuf {
        dirs.root_dir.join("downloads")
    }

    /// Uses the folder from the command line. Without one, `shared` keeps other computers out of
    /// the user's own folder.
    pub fn choose_dest_dir(&mut self, given: Option<PathBuf>, shared: bool) {
        if let Some(dir) = given {
            self.default_dest_dir = dir;
        } else if shared {
            self.default_dest_dir = Self::private_downloads_dir(&self.dirs);
        }
    }

    pub fn from_app_dirs(dirs: AppDirs) -> Self {
        // A portable copy keeps its files with it, and a service account has no such folder.
        let default_dest_dir = Some(&dirs)
            .filter(|dirs| !dirs.is_portable())
            .and_then(|_| dm_platform::user_downloads_dir())
            .unwrap_or_else(|| Self::private_downloads_dir(&dirs));
        Self {
            dirs,
            default_dest_dir,
            transport_config: TransportConfig::default(),
            sqlite_synchronous_full: false,
            started_by_hand: false,
            #[cfg(feature = "remote")]
            remote: None,
        }
    }
}

/// Running `downdeck-daemon` instance holding its single-instance lock, IPC server
/// handle, bearer token path, and orchestrator reference.
pub struct DaemonRuntime {
    pub endpoint: IpcEndpoint,
    pub token_path: PathBuf,
    pub token: BearerToken,
    pub manager: Arc<DownloadManager>,
    pub shutdown: CancellationToken,
    _lock: SingleInstanceLock,
    server_task: Option<JoinHandle<Result<(), IpcError>>>,
    #[cfg(feature = "remote")]
    remote_task: Option<JoinHandle<Result<(), IpcError>>>,
}

impl DaemonRuntime {
    /// Boots the daemon:
    /// 1. Acquires exclusive single-instance lockfile (`LockFileEx` / `flock`).
    /// 2. Opens `SqliteStore` (`rusqlite 0.44` / SQLite `3.55.0`) and runs
    ///    `W1–W5` startup crash-consistency reconciliation.
    /// 3. Generates & writes a 256-bit CSPRNG bearer token (`0600` / user DACL).
    /// 4. Binds OS-secured local IPC (UDS / Windows `NamedPipeListener`) and
    ///    spawns the authenticated `axum` HTTP + WebSocket server.
    pub async fn start(config: DaemonConfig) -> Result<Self, String> {
        Self::start_with_storage(config, Arc::new(CoalescedPositionedStorage::new())).await
    }

    /// Boots the daemon with a caller-provided [`CoalescedPositionedStorage`]
    /// (used for deterministic `ENOSPC` and disk-fault injection tests).
    pub async fn start_with_storage(
        config: DaemonConfig,
        storage: Arc<CoalescedPositionedStorage>,
    ) -> Result<Self, String> {
        let source = Arc::new(dm_platform::metered::ConnectionCostMonitor::new());
        Self::start_with(config, storage, source, metered::POLL).await
    }

    /// Boots the daemon with every replaceable part given by the caller: `metered_source` is
    /// asked for the connection cost every `metered_poll`.
    #[allow(clippy::too_many_lines)]
    pub async fn start_with(
        config: DaemonConfig,
        storage: Arc<CoalescedPositionedStorage>,
        metered_source: Arc<dyn metered::MeteredSource>,
        metered_poll: Duration,
    ) -> Result<Self, String> {
        let lock = SingleInstanceLock::try_acquire(&config.dirs.lock_path())
            .map_err(|e| format!("failed to acquire daemon lock: {e}"))?;

        let mut db_cfg = DbConfig::new(config.dirs.db_path());
        db_cfg.synchronous_full = config.sqlite_synchronous_full;
        let (store, open_report) =
            SqliteStore::open(db_cfg).map_err(|e| format!("failed opening SQLite store: {e}"))?;
        if let Some(ref qpath) = open_report.quarantined_db_path {
            warn!(path = %qpath.display(), "quarantined corrupt SQLite database on startup");
        }
        let store = Arc::new(store);

        let rec_report = store
            .reconcile_startup(Arc::new(StorageRecoveryHooks))
            .await
            .map_err(|e| format!("startup W1–W5 crash reconciliation failed: {e}"))?;
        info!(
            sqlite_version = %open_report.sqlite_version,
            paused_recovered = rec_report.paused_recovered.len(),
            finalized_from_temp = rec_report.finalized_from_temp.len(),
            reconciled_completed = rec_report.reconciled_completed.len(),
            "startup crash reconciliation completed"
        );

        #[cfg(feature = "remote")]
        let remote_boot = match config.remote.as_ref() {
            Some(args) => Some(remote_boot::prepare(args, &config.default_dest_dir, &store).await?),
            None => None,
        };

        let transport = Arc::new(
            SecureHttpTransport::new(config.transport_config)
                .map_err(|e| format!("failed initializing HTTP transport: {e}"))?,
        );
        let shutdown = CancellationToken::new();
        let portable = matches!(config.dirs.mode, AppMode::Portable(_));
        let sidecars_dir = config.dirs.root_dir.join("sidecars");
        let config_dir = config.dirs.config_dir.clone();

        let manager = Arc::new(
            DownloadManager::new(
                Arc::clone(&store),
                Arc::clone(&transport),
                storage,
                config.default_dest_dir,
                sidecars_dir,
                config_dir,
                portable,
                shutdown.clone(),
            )
            .await,
        );
        if config.started_by_hand {
            manager.set_started_by_hand();
        }
        #[cfg(feature = "plugins")]
        match plugins_api::PluginService::new(&config.dirs.root_dir, &transport) {
            Ok(service) => manager.set_plugins(service),
            Err(e) => warn!(code = e.code(), "plugin support unavailable"),
        }
        let mgr_kill = Arc::clone(&manager);
        let _kill_watcher = protocols_api::spawn_vpn_kill_switch_watcher(
            transport,
            shutdown.clone(),
            Arc::new(move |reason| {
                mgr_kill.pause_active_for_kill_switch(&reason);
            }),
        );

        orchestrator::spawn_speed_governor(Arc::clone(&manager), shutdown.clone());
        orchestrator::spawn_queue_clock(Arc::clone(&manager), shutdown.clone());
        orchestrator::spawn_watcher(Arc::clone(&manager), shutdown.clone());
        orchestrator::spawn_awake_watcher(Arc::clone(&manager), shutdown.clone());
        metered::spawn_metered_watcher(
            Arc::clone(&manager),
            metered_source,
            metered_poll,
            shutdown.clone(),
        );

        manager
            .continue_unfinished(&rec_report.paused_recovered)
            .await;
        manager.continue_sharing();

        let endpoint = IpcEndpoint::from_app_dirs(&config.dirs)
            .map_err(|e| format!("failed resolving IPC endpoint: {e}"))?;
        let token = BearerToken::generate()
            .map_err(|e| format!("failed generating IPC bearer token: {e}"))?;
        let token_path = IpcEndpoint::token_path(&config.dirs);
        token
            .write_to_file(&token_path)
            .map_err(|e| format!("failed writing IPC bearer token: {e}"))?;

        let service: Arc<dyn DaemonService> = Arc::new(DaemonServiceAdapter(Arc::clone(&manager)));
        #[cfg(feature = "remote")]
        let (server_task, remote_task) = if let Some(boot) = remote_boot {
            manager.set_remote_insecure(boot.state.cfg.insecure);
            let local_router = dm_ipc::build_router_with_remote(
                Arc::clone(&service),
                token.clone(),
                Arc::clone(&boot.state),
            );
            let local = tokio::spawn(dm_ipc::serve_ipc_router(
                endpoint.clone(),
                local_router,
                shutdown.clone(),
            ));
            let remote = tokio::spawn(dm_ipc::remote::serve_remote(
                boot.listener,
                Arc::clone(&service),
                boot.state,
                shutdown.clone(),
            ));
            (local, Some(remote))
        } else {
            let local = tokio::spawn(serve_ipc(
                endpoint.clone(),
                token.clone(),
                service,
                shutdown.clone(),
            ));
            (local, None)
        };
        #[cfg(not(feature = "remote"))]
        let server_task = tokio::spawn(serve_ipc(
            endpoint.clone(),
            token.clone(),
            service,
            shutdown.clone(),
        ));

        Ok(Self {
            endpoint,
            token_path,
            token,
            manager,
            shutdown,
            _lock: lock,
            server_task: Some(server_task),
            #[cfg(feature = "remote")]
            remote_task,
        })
    }

    /// Waits until shutdown is signalled (via IPC `/v1/daemon/shutdown` or OS signal),
    /// then drains active downloads (`dirty = 0`), truncates WAL, and removes `daemon.token`.
    pub async fn wait_and_shutdown(mut self) -> Result<(), String> {
        self.shutdown.cancelled().await;
        self.manager
            .drain_for_shutdown(GRACEFUL_SHUTDOWN_TIMEOUT)
            .await;
        if let Some(handle) = self.server_task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }
        #[cfg(feature = "remote")]
        if let Some(handle) = self.remote_task.take() {
            let _ = tokio::time::timeout(Duration::from_secs(2), handle).await;
        }
        let _ = std::fs::remove_file(&self.token_path);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use dm_platform::{AppMode, resolve_app_dirs};

    #[test]
    fn new_files_go_to_the_downloads_folder_of_the_user() {
        let root = tempfile::tempdir().unwrap();
        let portable = resolve_app_dirs(Some(root.path()), None).unwrap();
        let private = portable.root_dir.join("downloads");
        let mut installed = portable.clone();
        installed.mode = AppMode::Standard;

        assert_eq!(
            DaemonConfig::from_app_dirs(portable).default_dest_dir,
            private
        );
        let mut config = DaemonConfig::from_app_dirs(installed);
        let expected = dm_platform::user_downloads_dir().unwrap_or_else(|| private.clone());
        assert_eq!(config.default_dest_dir, expected);
        config.choose_dest_dir(None, false);
        assert_eq!(config.default_dest_dir, expected);
        // Other computers never get the user's own folder without being told to.
        config.choose_dest_dir(None, true);
        assert_eq!(config.default_dest_dir, private);
        config.choose_dest_dir(Some(root.path().to_path_buf()), true);
        assert_eq!(config.default_dest_dir, root.path());
    }
}
