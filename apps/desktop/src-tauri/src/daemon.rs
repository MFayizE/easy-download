//! `downdeck-daemon` discovery, adoption, sidecar spawning, and connection supervision.
//!
//! The desktop shell is a thin client: it first looks for an already-running daemon for the
//! current mode (standard vs portable) using the same `dm-platform` runtime paths, token file and
//! `GET /v1/health` probe as the CLI, **adopts** it when found, and only spawns the bundled
//! sidecar when none answers. Connection state is emitted to the UI; error text shown to the UI is
//! deliberately coarse so no token, pipe name, or socket path can leak through it.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_ipc::{IpcClient, IpcError};
use dm_platform::{AppDirs, AppMode};
use dm_protocol::v1::{HealthResponse, ShutdownRequest};
use serde::Serialize;

/// Upper bound for sidecar startup (`GET /v1/health` polled with bounded backoff).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A single health probe may not block longer than this.
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// Graceful daemon shutdown budget requested on explicit "quit and stop daemon".
const SHUTDOWN_TIMEOUT_MS: u64 = 5_000;

/// Supervised daemon connection state, emitted to the UI as `daemon-connection`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ConnectionState {
    Starting,
    Connected {
        daemon_version: String,
        portable: bool,
    },
    Disconnected {
        reason: String,
    },
}

/// How the sidecar is launched. A trait so tests can substitute an in-process mock daemon.
pub trait DaemonSpawner: Send + Sync + 'static {
    /// Starts a detached `downdeck-daemon` for `dirs`' mode. Must not block on daemon readiness.
    fn spawn(&self, dirs: &AppDirs) -> Result<(), SpawnError>;
}

/// Failure to launch the sidecar (deliberately carries no path).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnError {
    BinaryNotFound,
    LaunchFailed,
}

impl fmt::Display for SpawnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BinaryNotFound => f.write_str("bundled downdeck-daemon binary not found"),
            Self::LaunchFailed => f.write_str("launching downdeck-daemon failed"),
        }
    }
}

impl std::error::Error for SpawnError {}

fn daemon_file_name() -> &'static str {
    if cfg!(windows) {
        "downdeck-daemon.exe"
    } else {
        "downdeck-daemon"
    }
}

/// Locates the daemon binary: (debug builds only) `DOWNDECK_DAEMON_BIN`, then a sibling of the
/// running executable (where Tauri places the bundled `externalBin`), then (debug builds only) a
/// `target/{debug,release,dist}` build output in an ancestor workspace.
#[must_use]
pub fn locate_daemon_binary(
    current_exe: &Path,
    env_override: Option<&OsStr>,
    allow_dev_search: bool,
) -> Option<PathBuf> {
    if allow_dev_search && let Some(path) = env_override.map(PathBuf::from).filter(|p| p.is_file())
    {
        return Some(path);
    }
    let exe_dir = current_exe.parent()?;
    let sibling = exe_dir.join(daemon_file_name());
    if sibling.is_file() {
        return Some(sibling);
    }
    if allow_dev_search {
        for ancestor in exe_dir.ancestors().skip(1).take(6) {
            for profile in ["debug", "release", "dist"] {
                let candidate = ancestor
                    .join("target")
                    .join(profile)
                    .join(daemon_file_name());
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// The bundled daemon program of the running shell.
#[must_use]
pub fn daemon_binary() -> Option<PathBuf> {
    let current = std::env::current_exe().ok()?;
    let env_override = std::env::var_os("DOWNDECK_DAEMON_BIN");
    locate_daemon_binary(&current, env_override.as_deref(), cfg!(debug_assertions))
}

/// Production spawner: launches the bundled sidecar detached, passing `--portable <root>`
/// whenever portable mode is active so the daemon and the shell always agree on the mode.
#[derive(Debug, Default)]
pub struct SidecarSpawner;

impl DaemonSpawner for SidecarSpawner {
    fn spawn(&self, dirs: &AppDirs) -> Result<(), SpawnError> {
        let exe = daemon_binary().ok_or(SpawnError::BinaryNotFound)?;
        let mut args: Vec<OsString> = Vec::new();
        if let AppMode::Portable(root) = &dirs.mode {
            args.push(OsString::from("--portable"));
            args.push(root.as_os_str().to_os_string());
        }
        dm_platform::spawn_detached_background(&exe, &args).map_err(|_| SpawnError::LaunchFailed)
    }
}

/// Maps an IPC error to text that is safe to show in the UI (no paths, pipe names, or tokens).
#[must_use]
pub fn public_reason(err: &IpcError) -> String {
    match err {
        IpcError::DaemonUnavailable(_) => "The download daemon is not reachable.",
        IpcError::Unauthorized(_) => "The daemon rejected the local credentials.",
        IpcError::Api { .. } => "The daemon returned an error.",
        IpcError::Protocol(_) => "The daemon sent an unexpected response.",
        IpcError::Io(_) => "Local daemon communication failed.",
        IpcError::Platform(_) => "The local daemon location could not be resolved.",
    }
    .to_owned()
}

/// Result of the quit-time daemon decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitOutcome {
    /// No reachable daemon; nothing to stop.
    NoDaemon,
    /// Daemon left running (default, and always when downloads are active without an explicit stop).
    DaemonKept { active_downloads: u32 },
    /// Explicitly requested and acknowledged by the daemon.
    DaemonStopped,
    /// Explicitly requested but the daemon refused or was unreachable.
    StopFailed,
}

type Emitter = Box<dyn Fn(&ConnectionState) + Send + Sync>;

struct Inner {
    state: ConnectionState,
    client: Option<IpcClient>,
}

/// Owns the daemon connection for the whole app lifetime.
pub struct Supervisor {
    dirs: AppDirs,
    spawner: Arc<dyn DaemonSpawner>,
    timeout: Duration,
    inner: Mutex<Inner>,
    connect_gate: tokio::sync::Mutex<()>,
    emitter: Emitter,
}

impl fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Supervisor")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl Supervisor {
    #[must_use]
    pub fn new(
        dirs: AppDirs,
        spawner: Arc<dyn DaemonSpawner>,
        timeout: Duration,
        emitter: Emitter,
    ) -> Self {
        Self {
            dirs,
            spawner,
            timeout,
            inner: Mutex::new(Inner {
                state: ConnectionState::Disconnected {
                    reason: "Not connected yet.".to_owned(),
                },
                client: None,
            }),
            connect_gate: tokio::sync::Mutex::new(()),
            emitter,
        }
    }

    /// Current connection state.
    #[must_use]
    pub fn state(&self) -> ConnectionState {
        self.inner.lock().map_or_else(
            |_| ConnectionState::Disconnected {
                reason: "Internal state unavailable.".to_owned(),
            },
            |g| g.state.clone(),
        )
    }

    /// A clone of the live client, only while `Connected`.
    #[must_use]
    pub fn client(&self) -> Option<IpcClient> {
        self.inner
            .lock()
            .ok()
            .filter(|g| matches!(g.state, ConnectionState::Connected { .. }))
            .and_then(|g| g.client.clone())
    }

    fn set(&self, state: &ConnectionState, client: Option<IpcClient>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state = state.clone();
            g.client = client;
        }
        (self.emitter)(state);
    }

    /// Marks the connection lost (a command observed an unreachable/unauthorized daemon).
    pub fn mark_disconnected(&self, reason: String) {
        self.set(&ConnectionState::Disconnected { reason }, None);
    }

    /// The data folder of this installation. Never shown or sent to the web view.
    #[must_use]
    pub fn data_root(&self) -> &Path {
        &self.dirs.root_dir
    }

    /// Returns the resolved operating mode (Standard or Portable root).
    #[must_use]
    pub fn app_mode(&self) -> &dm_platform::AppMode {
        &self.dirs.mode
    }

    async fn probe(&self) -> Result<(IpcClient, HealthResponse), IpcError> {
        let client = IpcClient::from_app_dirs(&self.dirs)?;
        let health = tokio::time::timeout(PROBE_TIMEOUT, client.health())
            .await
            .map_err(|_| IpcError::DaemonUnavailable("health probe timed out".to_owned()))??;
        Ok((client, health))
    }

    fn connected(&self, client: IpcClient, health: &HealthResponse) -> ConnectionState {
        let state = ConnectionState::Connected {
            daemon_version: health.daemon_version.clone(),
            portable: health.portable,
        };
        self.set(&state, Some(client));
        state
    }

    fn fail(&self, reason: &str) -> ConnectionState {
        let state = ConnectionState::Disconnected {
            reason: reason.to_owned(),
        };
        self.set(&state, None);
        state
    }

    /// Discovers and adopts a running daemon, otherwise spawns the sidecar and waits up to the
    /// configured timeout. A concurrent call while one is in flight returns the current state
    /// instead of racing (so the sidecar is never spawned twice).
    pub async fn connect(&self) -> ConnectionState {
        let Ok(_gate) = self.connect_gate.try_lock() else {
            return self.state();
        };
        self.set(&ConnectionState::Starting, None);

        // 1. Adopt an existing daemon (never spawn a duplicate).
        if let Ok((client, health)) = self.probe().await {
            return self.connected(client, &health);
        }

        // 2. Spawn the bundled sidecar.
        if let Err(err) = self.spawner.spawn(&self.dirs) {
            return self.fail(match err {
                SpawnError::BinaryNotFound => "The bundled download daemon could not be found.",
                SpawnError::LaunchFailed => "The bundled download daemon could not be started.",
            });
        }

        // 3. Poll /v1/health with bounded backoff.
        let deadline = Instant::now() + self.timeout;
        let mut delay = Duration::from_millis(25);
        loop {
            if let Ok((client, health)) = self.probe().await {
                return self.connected(client, &health);
            }
            if Instant::now() >= deadline {
                return self.fail("The download daemon did not become ready in time.");
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_millis(250));
        }
    }

    /// Decides what happens to the daemon on quit. The daemon is **kept running** unless the user
    /// explicitly asked to stop it; active downloads are never stopped implicitly.
    pub async fn prepare_quit(&self, stop_daemon: bool) -> QuitOutcome {
        let Some(client) = self.client() else {
            return QuitOutcome::NoDaemon;
        };
        let Ok(health) = tokio::time::timeout(PROBE_TIMEOUT, client.health())
            .await
            .map_err(|_| ())
            .and_then(|r| r.map_err(|_| ()))
        else {
            return QuitOutcome::NoDaemon;
        };
        if !stop_daemon {
            return QuitOutcome::DaemonKept {
                active_downloads: health.active_downloads,
            };
        }
        match client
            .shutdown(ShutdownRequest {
                timeout_ms: SHUTDOWN_TIMEOUT_MS,
            })
            .await
        {
            Ok(()) => QuitOutcome::DaemonStopped,
            Err(_) => QuitOutcome::StopFailed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn sibling_binary_is_found_and_dev_search_is_gated() {
        let dir = TempDir::new().expect("tempdir");
        let exe = dir.path().join("downdeck-desktop.exe");
        assert_eq!(locate_daemon_binary(&exe, None, false), None);

        let sibling = dir.path().join(daemon_file_name());
        fs::write(&sibling, b"x").expect("write");
        assert_eq!(locate_daemon_binary(&exe, None, false), Some(sibling));
    }

    #[test]
    fn env_override_is_honored_only_when_dev_search_is_allowed() {
        let dir = TempDir::new().expect("tempdir");
        let exe_dir = dir.path().join("app");
        fs::create_dir_all(&exe_dir).expect("mkdir");
        let exe = exe_dir.join("downdeck-desktop.exe");
        let custom = dir.path().join("custom-daemon.exe");
        fs::write(&custom, b"x").expect("write");

        assert_eq!(
            locate_daemon_binary(&exe, Some(custom.as_os_str()), false),
            None
        );
        assert_eq!(
            locate_daemon_binary(&exe, Some(custom.as_os_str()), true),
            Some(custom)
        );
    }

    #[test]
    fn dev_search_finds_workspace_target_output() {
        let dir = TempDir::new().expect("tempdir");
        let exe_dir = dir
            .path()
            .join("apps")
            .join("desktop")
            .join("src-tauri")
            .join("target")
            .join("debug");
        fs::create_dir_all(&exe_dir).expect("mkdir");
        let built = dir.path().join("target").join("release");
        fs::create_dir_all(&built).expect("mkdir");
        let daemon = built.join(daemon_file_name());
        fs::write(&daemon, b"x").expect("write");
        let exe = exe_dir.join("downdeck-desktop.exe");

        assert_eq!(locate_daemon_binary(&exe, None, true), Some(daemon));
        assert_eq!(locate_daemon_binary(&exe, None, false), None);
    }

    #[test]
    fn public_reasons_never_contain_paths_or_tokens() {
        let secrets = [
            IpcError::DaemonUnavailable(
                r"cannot read daemon token `C:\Users\me\run\daemon.token`".into(),
            ),
            IpcError::Unauthorized("token deadbeef rejected at \\\\.\\pipe\\downdeck-x".into()),
            IpcError::Protocol("/tmp/dd-1000-abc/daemon.sock".into()),
        ];
        for e in &secrets {
            let reason = public_reason(e);
            for needle in [
                "daemon.token",
                "pipe",
                "daemon.sock",
                "deadbeef",
                "C:\\",
                "/tmp",
            ] {
                assert!(!reason.contains(needle), "{reason}");
            }
        }
    }

    #[test]
    fn connection_state_serializes_as_tagged_camel_case() {
        let v = serde_json::to_value(ConnectionState::Connected {
            daemon_version: "0.1.0".into(),
            portable: true,
        })
        .expect("json");
        assert_eq!(v["state"], "connected");
        assert_eq!(v["daemonVersion"], "0.1.0");
        assert_eq!(v["portable"], true);
        assert_eq!(
            serde_json::to_value(ConnectionState::Starting).expect("json")["state"],
            "starting"
        );
    }
}
