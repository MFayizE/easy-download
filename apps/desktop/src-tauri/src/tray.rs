//! System tray: Show, Pause all, Resume all, Silent mode (check item), Quit.
//!
//! The tray host is what keeps the process alive while the main window is destroyed
//! (`window.destroy()`); see `lib.rs` for the `ExitRequested` guard. If the platform cannot create
//! a tray (e.g. Linux without StatusNotifier/AppIndicator) [`init`] returns an error and the shell
//! falls back to normal minimize / quit-on-close behavior.

use std::sync::Mutex;
use std::sync::atomic::Ordering;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::state::AppState;
use crate::window::show_main_window;

pub const ID_SHOW: &str = "show";
pub const ID_PAUSE_ALL: &str = "pause_all";
pub const ID_RESUME_ALL: &str = "resume_all";
pub const ID_SILENT: &str = "silent_mode";
pub const ID_QUIT: &str = "quit";
pub const ID_QUIT_STOP: &str = "quit_stop_daemon";

/// macOS: a monochrome template image, which the system recolours for the menu bar.
#[cfg(target_os = "macos")]
const TRAY_ICON: Image<'static> = tauri::include_image!("icons/tray-dark@2x.png");
/// Windows and Linux: the coloured tile. Template icons exist only on macOS, and the theme that
/// Tauri reports is the theme of the app, not of the taskbar; the tile is visible on both.
#[cfg(not(target_os = "macos"))]
const TRAY_ICON: Image<'static> = tauri::include_image!("icons/32x32.png");

/// Managed handle to the tray's "Silent mode" check item so UI toggles can keep it in sync.
pub struct TraySilentItem<R: Runtime>(pub Mutex<Option<CheckMenuItem<R>>>);

/// Updates the tray's "Silent mode" checkmark when toggled from the UI.
pub fn set_silent_checked<R: Runtime>(app: &AppHandle<R>, checked: bool) {
    if let Some(item_state) = app.try_state::<TraySilentItem<R>>()
        && let Ok(guard) = item_state.0.lock()
        && let Some(item) = guard.as_ref()
    {
        let _ = item.set_checked(checked);
    }
}

/// Builds the tray icon and menu. Marks `tray_available` on success.
pub fn init<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<TrayIcon<R>> {
    let silent_initial = app
        .try_state::<AppState>()
        .is_some_and(|s| s.ui.silent_mode());

    let show = MenuItem::with_id(app, ID_SHOW, "Show Downdeck", true, None::<&str>)?;
    let pause = MenuItem::with_id(app, ID_PAUSE_ALL, "Pause all", true, None::<&str>)?;
    let resume = MenuItem::with_id(app, ID_RESUME_ALL, "Resume all", true, None::<&str>)?;
    let silent = CheckMenuItem::with_id(
        app,
        ID_SILENT,
        "Silent mode",
        true,
        silent_initial,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, ID_QUIT, "Quit (downloads go on)", true, None::<&str>)?;
    let quit_stop = MenuItem::with_id(
        app,
        ID_QUIT_STOP,
        "Quit and stop all downloads",
        true,
        None::<&str>,
    )?;
    let sep_a = PredefinedMenuItem::separator(app)?;
    let sep_b = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &show, &sep_a, &pause, &resume, &silent, &sep_b, &quit, &quit_stop,
        ],
    )?;

    let tray = TrayIconBuilder::with_id("main-tray")
        .icon_templated(TRAY_ICON)
        .tooltip("Downdeck")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu_event(app, event.id().as_ref()))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                let _ = show_main_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(TraySilentItem(Mutex::new(Some(silent))));

    if let Some(state) = app.try_state::<AppState>() {
        state.tray_available.store(true, Ordering::SeqCst);
    }
    Ok(tray)
}

fn handle_menu_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    match id {
        ID_SHOW => {
            let _ = show_main_window(app);
        }
        ID_PAUSE_ALL | ID_RESUME_ALL => {
            let handle = app.clone();
            let pause = id == ID_PAUSE_ALL;
            tauri::async_runtime::spawn(async move {
                crate::commands::bulk_from_tray(&handle, pause).await;
            });
        }
        ID_SILENT => {
            if let Some(state) = app.try_state::<AppState>() {
                // The check item flips itself on click; mirror the toggled value.
                let new_val = !state.ui.silent_mode();
                state.ui.set_silent_mode(new_val);
                let _ = state.ui.persist();
                let _ = app.emit("silent-mode-changed", new_val);
            }
        }
        ID_QUIT => crate::lifecycle::quit(app, false),
        ID_QUIT_STOP => crate::lifecycle::quit(app, true),
        _ => {}
    }
}
