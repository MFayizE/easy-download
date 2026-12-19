//! Process-wide application state managed by Tauri (`AppState`).
//!
//! Holds the daemon [`Supervisor`] (which owns the `IpcClient` and, inside it, the bearer token —
//! never exposed, `Debug`-redacted), the quit flag that keeps the tray host alive, and UI state.

use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use dm_platform::{AppDirs, AppMode};

use crate::bridge::EventBridge;
use crate::daemon::Supervisor;
use crate::ui_state::UiStore;

/// What the shell knows about its own portable/standard mode (display data only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortableInfo {
    pub portable: bool,
    /// Data directory shown in the UI tooltip (portable mode only).
    pub data_dir: Option<String>,
}

impl PortableInfo {
    #[must_use]
    pub fn from_dirs(dirs: &AppDirs) -> Self {
        match &dirs.mode {
            AppMode::Portable(_) => Self {
                portable: true,
                data_dir: Some(dirs.root_dir.to_string_lossy().into_owned()),
            },
            AppMode::Standard => Self {
                portable: false,
                data_dir: None,
            },
        }
    }
}

pub struct AppState {
    pub supervisor: Arc<Supervisor>,
    pub portable: PortableInfo,
    pub ui: UiStore,
    /// Set only by an explicit quit (tray Quit / `quit_app` / `quit_and_stop_daemon`).
    /// While `false`, `RunEvent::ExitRequested` from the last window closing is prevented so the
    /// tray host stays resident.
    pub explicit_quit: AtomicBool,
    pub tray_available: AtomicBool,
    /// Re-entrancy guard for `destroy_to_tray()` (reset inside `create_main_window()`).
    pub destroying: AtomicBool,
    /// Validated URLs received from argv (first launch or a second instance), awaiting the UI.
    pub pending_urls: Mutex<Vec<String>>,
    /// Single Rust-owned `/v1/events` WebSocket bridge handle.
    pub bridge: Mutex<Option<EventBridge>>,
}

impl AppState {
    #[must_use]
    pub fn new(
        supervisor: Arc<Supervisor>,
        portable: PortableInfo,
        ui: UiStore,
        initial_urls: Vec<String>,
    ) -> Self {
        Self {
            supervisor,
            portable,
            ui,
            explicit_quit: AtomicBool::new(false),
            tray_available: AtomicBool::new(false),
            destroying: AtomicBool::new(false),
            pending_urls: Mutex::new(initial_urls),
            bridge: Mutex::new(None),
        }
    }
}

impl fmt::Debug for AppState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppState")
            .field("supervisor", &self.supervisor)
            .field("portable", &self.portable)
            .finish_non_exhaustive()
    }
}
