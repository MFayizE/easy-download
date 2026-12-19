//! Explicit-quit handling shared by the tray menu and the quit commands.

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, Runtime};

use crate::state::AppState;

/// Quits the application for real: sets `explicit_quit` (so `RunEvent::ExitRequested` is no longer
/// prevented), persists UI state, optionally stops the daemon (only when explicitly requested;
/// otherwise the daemon is left running, even with active downloads), then exits.
pub fn quit<R: Runtime>(app: &AppHandle<R>, stop_daemon: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        app.exit(0);
        return;
    };
    state.explicit_quit.store(true, Ordering::SeqCst);
    let _ = state.ui.persist();

    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(state) = handle.try_state::<AppState>() {
            let _ = state.supervisor.prepare_quit(stop_daemon).await;
        }
        handle.exit(0);
    });
}
