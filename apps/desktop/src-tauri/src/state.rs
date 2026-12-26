//! Process-wide application state managed by Tauri (`AppState`).
//!
//! Holds the daemon [`Supervisor`] (which owns the `IpcClient` and, inside it, the bearer token —
//! never exposed, `Debug`-redacted), the quit flag that keeps the tray host alive, and UI state.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicIsize};
use std::sync::{Arc, Mutex};

use dm_platform::{AppDirs, AppMode};

use crate::arrival::Arrivals;
use crate::bridge::EventBridge;
use crate::clipboard::ClipboardMonitor;
use crate::commands::FolderChoice;
use crate::daemon::Supervisor;
use crate::notifications::NotificationCoalescer;
use crate::progress_window::ProgressWindow;
use crate::save_prompt::SavePrompt;
use crate::ui_state::UiStore;

/// Recent item displayed inside the floating Drop Basket (last 5 enqueued).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BasketItemView {
    pub id: String,
    pub label: String,
    pub state: dm_protocol::v1::DownloadState,
}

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
    /// The main window has the focus, as its events say. Not used on Windows, see
    /// [`crate::window::user_works_in_main_window`].
    pub main_focused: AtomicBool,
    /// The `HWND` of the main window on Windows; `0` while it is closed.
    pub main_window: AtomicIsize,
    pub main_minimized: AtomicBool,
    /// Validated URLs received from argv (first launch or a second instance), awaiting the UI.
    pub pending_urls: Mutex<Vec<String>>,
    /// Single Rust-owned `/v1/events` WebSocket bridge handle.
    pub bridge: Mutex<Option<EventBridge>>,
    /// Coalesced OS notification rate limiter (`<= 1 / 2 s`).
    pub notifications: Mutex<NotificationCoalescer>,
    /// Last 5 enqueued URLs for the floating Drop Basket.
    pub basket_recent: Mutex<Vec<BasketItemView>>,
    /// Bounded `id -> filename` lookup cache (cap 512) for silent-mode OS completion notifications.
    pub filename_cache: Mutex<std::collections::HashMap<String, String>>,
    /// The download whose segments a window shows, by the label of the window.
    inspected: Mutex<BTreeMap<String, String>>,
    /// Verified signed update artifact awaiting user-confirmed download/open (url, sha256, download_id).
    pub verified_update: Mutex<Option<(String, String, Option<String>)>>,
    /// Rust-only opt-in clipboard URL monitor (strictly OFF by default).
    pub clipboard: ClipboardMonitor,
    /// Armed session-only power action set ONLY when the daemon emits
    /// `DownloadEvent::QueueDrainedPowerAction`. Cleared on `set_power_action("none")` or consume.
    pub armed_power_countdown: Mutex<Option<dm_protocol::v1::SessionPowerActionDto>>,
    /// Folders that were shown to the web view: the last one picked, and the recent ones.
    offered_folders: Mutex<(Option<String>, Vec<String>)>,
    /// The last file that the user chose in the file window.
    picked_file: Mutex<Option<String>>,
    /// The downloads that have started since the app runs.
    pub arrivals: Arrivals,
    pub save_prompt: SavePrompt,
    pub progress_window: ProgressWindow,
    /// The `HWND` of the progress window on Windows; `0` while it is closed.
    pub progress_handle: AtomicIsize,
}

impl AppState {
    #[must_use]
    pub fn new(
        supervisor: Arc<Supervisor>,
        portable: PortableInfo,
        ui: UiStore,
        initial_urls: Vec<String>,
    ) -> Self {
        let initial_clipboard = ui.clipboard_monitor();
        Self {
            supervisor,
            portable,
            ui,
            explicit_quit: AtomicBool::new(false),
            tray_available: AtomicBool::new(false),
            destroying: AtomicBool::new(false),
            main_focused: AtomicBool::new(false),
            main_window: AtomicIsize::new(0),
            main_minimized: AtomicBool::new(false),
            pending_urls: Mutex::new(initial_urls),
            bridge: Mutex::new(None),
            notifications: Mutex::new(NotificationCoalescer::new()),
            basket_recent: Mutex::new(Vec::new()),
            filename_cache: Mutex::new(std::collections::HashMap::new()),
            inspected: Mutex::default(),
            verified_update: Mutex::new(None),
            clipboard: ClipboardMonitor::new(initial_clipboard),
            armed_power_countdown: Mutex::new(None),
            offered_folders: Mutex::default(),
            picked_file: Mutex::default(),
            arrivals: Arrivals::default(),
            save_prompt: SavePrompt::default(),
            progress_window: ProgressWindow::default(),
            progress_handle: AtomicIsize::new(0),
        }
    }

    /// The window with this label shows the segments of this download, or none any more.
    pub fn inspect(&self, window: &str, id: Option<String>) {
        if let Ok(mut inspected) = self.inspected.lock() {
            match id {
                Some(id) => inspected.insert(window.to_owned(), id),
                None => inspected.remove(window),
            };
        }
    }

    /// The downloads whose segments a window shows.
    #[must_use]
    pub fn inspected_ids(&self) -> Vec<String> {
        self.inspected
            .lock()
            .map(|inspected| inspected.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn offer_picked_file(&self, file: &str) {
        if let Ok(mut picked) = self.picked_file.lock() {
            *picked = Some(file.to_owned());
        }
    }

    /// The web view can send any path, but the user has to have chosen it.
    #[must_use]
    pub fn is_picked_file(&self, file: &str) -> bool {
        self.picked_file
            .lock()
            .is_ok_and(|picked| picked.as_deref() == Some(file))
    }

    pub fn offer_picked_folder(&self, folder: &str) {
        if let Ok(mut offered) = self.offered_folders.lock() {
            offered.0 = Some(folder.to_owned());
        }
    }

    pub fn offer_recent_folders(&self, folders: &[String]) {
        if let Ok(mut offered) = self.offered_folders.lock() {
            offered.1 = folders.to_vec();
        }
    }

    /// The path behind a choice of the web view, which itself sends no path.
    #[must_use]
    pub fn offered_folder(&self, choice: FolderChoice) -> Option<String> {
        let offered = self.offered_folders.lock().ok()?;
        match choice {
            FolderChoice::Picked => offered.0.clone(),
            FolderChoice::Recent(place) => offered.1.get(place).cloned(),
        }
    }

    pub fn record_basket_item(&self, item: BasketItemView) {
        if let Ok(mut list) = self.basket_recent.lock() {
            list.retain(|existing| existing.id != item.id);
            list.insert(0, item);
            list.truncate(5);
        }
    }

    pub fn remember_filename(&self, id: &str, filename: &str) {
        if id.is_empty() || filename.is_empty() {
            return;
        }
        if let Ok(mut map) = self.filename_cache.lock() {
            if map.len() >= 512
                && !map.contains_key(id)
                && let Some(evict_key) = map.keys().next().cloned()
            {
                map.remove(&evict_key);
            }
            map.insert(id.to_owned(), filename.to_owned());
        }
    }

    #[must_use]
    pub fn lookup_filename(&self, id: &str) -> Option<String> {
        self.filename_cache
            .lock()
            .ok()
            .and_then(|map| map.get(id).cloned())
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
