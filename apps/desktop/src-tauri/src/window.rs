//! Main-window construction, navigation hardening, geometry restore, and single-instance argv
//! handling. Both first launch and tray restore go through [`create_main_window`], so the
//! hardening (`on_navigation`, `on_new_window`) can never be skipped on one path.

use std::sync::atomic::Ordering;
use std::time::Instant;

use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Runtime, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};
use url::Url;

use crate::notifications::{NotificationMessage, send_os_notification};
use crate::state::AppState;
use crate::ui_state::{
    BASKET_SIZE, EXTRACT_HEIGHT, MonitorRect, SAVE_SIZE, validate_basket_position,
    validate_geometry,
};
use crate::validate::validate_url;

/// Label of the single main window (`tauri.conf.json` sets `"create": false`).
pub const MAIN_LABEL: &str = "main";
/// Label of the optional on-demand floating Drop Basket window (destroyed when disabled).
pub const BASKET_LABEL: &str = "drop-basket";
/// Label of the window that asks where to save browser downloads.
pub const SAVE_LABEL: &str = "save";
/// Start in the tray. The browser connector starts the app this way.
pub const BACKGROUND_FLAG: &str = "--background";

/// Returns `true` only for the application's own origin. Everything else — remote sites, `file:`,
/// `javascript:`, `data:`, `blob:`, look-alike hosts, userinfo tricks — is denied.
///
/// Allowed: `tauri://localhost` (macOS/Linux), `http(s)://tauri.localhost` (Windows/Android), and
/// the Vite dev server `http://127.0.0.1:1420` in debug builds only.
#[must_use]
pub fn is_allowed_navigation(url: &Url) -> bool {
    let host = url.host_str();
    let no_credentials = url.username().is_empty() && url.password().is_none();
    if !no_credentials {
        return false;
    }
    let target = (url.scheme(), host, url.port());
    matches!(
        target,
        ("tauri", Some("localhost"), None) | ("http" | "https", Some("tauri.localhost"), None)
    ) || (cfg!(debug_assertions) && target == ("http", Some("127.0.0.1"), Some(1420)))
}

/// Extracts valid download URLs from a forwarded `argv` (skipping `argv[0]`). Flags, files, and
/// anything that is not an `http`/`https` URL of at most 8 KiB are dropped.
#[must_use]
pub fn validate_forwarded_args<S: AsRef<str>>(argv: &[S]) -> Vec<String> {
    argv.iter()
        .skip(1)
        .filter_map(|arg| validate_url(arg.as_ref()).ok())
        .collect()
}

fn monitor_rects<R: Runtime>(app: &AppHandle<R>) -> Vec<MonitorRect> {
    let primary_pos = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|m| (m.position().x, m.position().y));
    let mut monitors: Vec<(bool, MonitorRect)> = app
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            let work = m.work_area();
            let is_primary = primary_pos == Some((m.position().x, m.position().y));
            (
                is_primary,
                MonitorRect {
                    x: work.position.x,
                    y: work.position.y,
                    width: work.size.width,
                    height: work.size.height,
                    scale_factor: m.scale_factor(),
                },
            )
        })
        .collect();
    monitors.sort_by_key(|(primary, _)| !*primary);
    monitors.into_iter().map(|(_, rect)| rect).collect()
}

/// Records the window's current *normal* bounds / maximized flag into the geometry tracker.
fn track_geometry<R: Runtime>(window: &WebviewWindow<R>) {
    let Some(state) = window.app_handle().try_state::<AppState>() else {
        return;
    };
    if window.is_minimized().unwrap_or(false) {
        return;
    }
    if window.is_maximized().unwrap_or(false) {
        state.ui.with_tracker(|t| t.set_maximized(true));
        return;
    }
    if window.is_fullscreen().unwrap_or(false) {
        return;
    }
    let (Ok(pos), Ok(size), Ok(scale)) = (
        window.outer_position(),
        window.inner_size(),
        window.scale_factor(),
    ) else {
        return;
    };
    if size.width == 0 || size.height == 0 || scale <= 0.0 {
        return;
    }
    state.ui.with_tracker(|t| {
        t.record_normal(
            pos.x,
            pos.y,
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
            scale,
        );
    });
}

/// Builds the `"main"` window hidden, applies monitor-validated geometry, then shows it (no
/// off-screen flash). Used for first launch **and** tray restore.
pub fn create_main_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<WebviewWindow<R>> {
    let started = Instant::now();
    if let Some(state) = app.try_state::<AppState>() {
        state.destroying.store(false, Ordering::SeqCst);
    }
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|w| w.label == MAIN_LABEL)
        .cloned()
        .ok_or(tauri::Error::WindowNotFound)?;

    // `data_directory` is intentionally NOT set: the WebView inherits `app_local_data_dir`, which
    // `AppDirectoriesOverride::Root` redirects to `./data/` in portable mode.
    let window = WebviewWindowBuilder::from_config(app, &config)?
        .visible(false)
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .on_document_title_changed(|_window, title| {
            crate::bench_ui::on_document_title_changed(&title);
        })
        .build()?;

    let saved = app
        .try_state::<AppState>()
        .and_then(|s| s.ui.saved_geometry());
    let placement = validate_geometry(saved.as_ref(), &monitor_rects(app));
    let _ = window.set_size(LogicalSize::new(placement.width, placement.height));
    match placement.position {
        Some((x, y)) => {
            let _ = window.set_position(PhysicalPosition::new(x, y));
        }
        None => {
            let _ = window.center();
        }
    }
    if placement.maximized {
        let _ = window.maximize();
    }
    track_geometry(&window);
    window.show()?;

    let handle = app.clone();
    window.on_window_event(move |event| on_window_event(&handle, event));

    if let Some(state) = app.try_state::<AppState>() {
        // The event of the first focus can be older than the handler above.
        let focused = window.is_focused().unwrap_or(false);
        state.main_focused.store(focused, Ordering::SeqCst);
        #[cfg(windows)]
        if let Ok(handle) = window.hwnd() {
            state.main_window.store(handle.0 as isize, Ordering::SeqCst);
        }
        state.clipboard.resume_if_enabled(app);
        if let Ok(guard) = state.bridge.lock()
            && let Some(bridge) = guard.as_ref()
        {
            bridge.set_window_visible(true);
        }
    }

    if std::env::var_os("DOWNDECK_TRACE_TIMINGS").is_some() {
        eprintln!(
            "[downdeck-desktop] main_window_built_and_shown_ms={}",
            started.elapsed().as_millis()
        );
    }
    Ok(window)
}

fn on_window_event<R: Runtime>(app: &AppHandle<R>, event: &WindowEvent) {
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let tray = tray_available(app);
            if tray {
                say_once_that_it_goes_on(app);
                destroy_to_tray(app);
            } else {
                // No tray host (e.g. Linux without StatusNotifier): closing really quits.
                crate::lifecycle::quit(app, false);
            }
        }
        WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
            if let Some(window) = app.get_webview_window(MAIN_LABEL) {
                track_geometry(&window);
            }
        }
        WindowEvent::Resized(_) => {
            if let Some(window) = app.get_webview_window(MAIN_LABEL) {
                let minimized = window.is_minimized().unwrap_or(false);
                on_minimized(app, minimized);
                if !minimized {
                    track_geometry(&window);
                }
            }
        }
        WindowEvent::Focused(focused) => {
            if let Some(state) = app.try_state::<AppState>() {
                state.main_focused.store(*focused, Ordering::SeqCst);
            }
        }
        _ => {}
    }
}

/// Whether the user sees the messages in the main window. `WebView2` does not report that it loses
/// the focus when its window is minimized, so on Windows the system itself is asked.
pub fn user_works_in_main_window(state: &AppState) -> bool {
    #[cfg(windows)]
    let works = dm_platform::is_foreground_window(state.main_window.load(Ordering::SeqCst));
    #[cfg(not(windows))]
    let works =
        state.main_focused.load(Ordering::SeqCst) && !state.main_minimized.load(Ordering::SeqCst);
    works
}

/// A minimized window stays in the taskbar and asks for fewer updates until it is back.
fn on_minimized<R: Runtime>(app: &AppHandle<R>, minimized: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.main_minimized.swap(minimized, Ordering::SeqCst) == minimized {
        return;
    }
    if let Ok(guard) = state.bridge.lock()
        && let Some(bridge) = guard.as_ref()
    {
        bridge.set_window_visible(!minimized);
    }
}

/// The first closed window: the program is not gone, and this says where it is.
fn say_once_that_it_goes_on<R: Runtime>(app: &AppHandle<R>) {
    let first = app
        .try_state::<AppState>()
        .is_some_and(|state| state.ui.take_tray_hint());
    if first {
        let place = if cfg!(target_os = "macos") {
            "in the menu bar"
        } else {
            "next to the clock"
        };
        let message = NotificationMessage {
            title: "Downdeck is still running".to_owned(),
            body: format!("Downloads go on. Use the icon {place} to open or quit Downdeck."),
        };
        send_os_notification(app, &message);
    }
}

fn tray_available<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.try_state::<AppState>()
        .is_some_and(|s| s.tray_available.load(Ordering::SeqCst))
}

/// Persists UI state synchronously, then **destroys** (not hides) the main window so the WebView
/// process is freed. The tray host stays resident because `ExitRequested` is prevented.
pub fn destroy_to_tray<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<AppState>()
        && state.destroying.swap(true, Ordering::SeqCst)
    {
        return;
    }
    let Some(window) = app.get_webview_window(MAIN_LABEL) else {
        return;
    };
    track_geometry(&window);
    if let Some(state) = app.try_state::<AppState>() {
        state.main_focused.store(false, Ordering::SeqCst);
        state.main_window.store(0, Ordering::SeqCst);
        state.main_minimized.store(false, Ordering::SeqCst);
        state.clipboard.park();
        let _ = state.ui.persist();
        if !state.ui.drop_basket_enabled() {
            destroy_drop_basket_window(app);
        }
        if let Ok(guard) = state.bridge.lock()
            && let Some(bridge) = guard.as_ref()
        {
            bridge.set_window_visible(false);
        }
    }
    // Run on the main thread's event loop (this may be called from inside a window event).
    let _ = app.run_on_main_thread(move || {
        let _ = window.destroy();
    });
}

/// Returns `true` when running inside a Linux Wayland session (where `alwaysOnTop` is
/// compositor-dependent and may degrade gracefully to a normal window).
#[must_use]
pub fn is_wayland_session() -> bool {
    cfg!(target_os = "linux")
        && (std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland")))
}

/// Creates the on-demand floating Drop Basket window (280 × 184, undecorated, `alwaysOnTop`,
/// `skipTaskbar`, non-resizable) with identical navigation hardening (`on_navigation` +
/// `on_new_window` deny) and no `data_directory` override.
pub fn create_drop_basket_window<R: Runtime>(
    app: &AppHandle<R>,
) -> tauri::Result<WebviewWindow<R>> {
    if let Some(existing) = app.get_webview_window(BASKET_LABEL) {
        let _ = existing.show();
        return Ok(existing);
    }

    let mut builder = WebviewWindowBuilder::new(
        app,
        BASKET_LABEL,
        WebviewUrl::App("drop-basket.html".into()),
    )
    .title("Downdeck Drop Basket")
    .inner_size(BASKET_SIZE.0, BASKET_SIZE.1)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .disable_drag_drop_handler()
    .visible(false)
    .on_navigation(is_allowed_navigation)
    .on_new_window(|_url, _features| NewWindowResponse::Deny);

    let saved_pos = app
        .try_state::<AppState>()
        .and_then(|s| s.ui.drop_basket_pos());
    if let Some((x, y)) = validate_basket_position(saved_pos, &monitor_rects(app)) {
        builder = builder.position(f64::from(x), f64::from(y));
    }

    let window = builder.build()?;
    window.show()?;

    let handle = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Moved(pos) => {
            if let Some(state) = handle.try_state::<AppState>() {
                state.ui.set_drop_basket_pos(Some((pos.x, pos.y)));
            }
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if let Some(state) = handle.try_state::<AppState>() {
                state.ui.set_drop_basket_enabled(false);
                let _ = state.ui.persist();
            }
            destroy_drop_basket_window(&handle);
        }
        _ => {}
    });

    Ok(window)
}

/// Destroys (never hides) the floating Drop Basket window so its WebView memory is reclaimed.
pub fn destroy_drop_basket_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(BASKET_LABEL) {
        if let Ok(pos) = window.outer_position()
            && let Some(state) = app.try_state::<AppState>()
        {
            state.ui.set_drop_basket_pos(Some((pos.x, pos.y)));
            let _ = state.ui.persist();
        }
        let _ = app.run_on_main_thread(move || {
            let _ = window.destroy();
        });
    }
}

/// Shows the window that asks where to save browser downloads, above the browser. Closing it keeps
/// the files where they are.
pub fn create_save_window<R: Runtime>(app: &AppHandle<R>, archive: bool) -> tauri::Result<()> {
    let height = SAVE_SIZE.1 + if archive { EXTRACT_HEIGHT } else { 0.0 };
    if let Some(existing) = app.get_webview_window(SAVE_LABEL) {
        if archive {
            let size = tauri::LogicalSize::new(SAVE_SIZE.0, height);
            existing.set_min_size(Some(size))?;
        }
        return existing.show();
    }
    let window = WebviewWindowBuilder::new(app, SAVE_LABEL, WebviewUrl::App("save.html".into()))
        .title("Save download")
        .inner_size(SAVE_SIZE.0, height)
        .min_inner_size(SAVE_SIZE.0, height)
        .maximizable(false)
        .minimizable(false)
        .always_on_top(true)
        .center()
        .visible(false)
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny)
        .build()?;
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(event, WindowEvent::Destroyed)
            && let Some(state) = handle.try_state::<AppState>()
        {
            state.save_prompt.clear();
        }
    });
    window.show()?;
    let _ = window.set_focus();
    Ok(())
}

pub fn destroy_save_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(SAVE_LABEL) {
        let _ = app.run_on_main_thread(move || {
            let _ = window.destroy();
        });
    }
}

/// Toggles the floating Drop Basket window and persists the new enabled state.
pub fn toggle_drop_basket_window<R: Runtime>(app: &AppHandle<R>) -> bool {
    let currently_open = app.get_webview_window(BASKET_LABEL).is_some();
    let next = !currently_open;
    if let Some(state) = app.try_state::<AppState>() {
        state.ui.set_drop_basket_enabled(next);
        let _ = state.ui.persist();
    }
    if next {
        let _ = create_drop_basket_window(app);
    } else {
        destroy_drop_basket_window(app);
    }
    next
}

/// Restores the window: focus an existing one, or rebuild it after a tray destroy.
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        let _ = window.unminimize();
        window.show()?;
        let _ = window.set_focus();
        return Ok(());
    }
    let window = create_main_window(app)?;
    let _ = window.set_focus();
    Ok(())
}

/// `tauri-plugin-single-instance` callback: validate forwarded URLs, queue them for the UI (never
/// silently enqueue), and restore/focus or recreate the main window.
pub fn on_second_instance<R: Runtime>(app: &AppHandle<R>, argv: &[String]) {
    if argv.iter().any(|arg| arg == BACKGROUND_FLAG) {
        return;
    }
    let urls = validate_forwarded_args(argv);
    if !urls.is_empty() {
        if let Some(state) = app.try_state::<AppState>()
            && let Ok(mut pending) = state.pending_urls.lock()
        {
            pending.extend(urls.iter().cloned());
        }
        let _ = app.emit("external-urls", &urls);
    }
    let _ = show_main_window(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(s: &str) -> bool {
        is_allowed_navigation(&Url::parse(s).expect("url"))
    }

    #[test]
    fn app_origins_are_allowed() {
        assert!(allowed("tauri://localhost"));
        assert!(allowed("tauri://localhost/index.html"));
        assert!(allowed("http://tauri.localhost/"));
        assert!(allowed("https://tauri.localhost/assets/x.js"));
        assert_eq!(allowed("http://127.0.0.1:1420/"), cfg!(debug_assertions));
    }

    #[test]
    fn external_and_dangerous_urls_are_denied() {
        for bad in [
            "https://example.com",
            "http://example.com/",
            "file:///etc/passwd",
            "file:///C:/Windows/win.ini",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "blob:http://tauri.localhost/uuid",
            "about:blank",
            "ftp://tauri.localhost/",
            "ws://tauri.localhost/",
            // look-alike hosts and credentials tricks
            "http://tauri.localhost.evil.com/",
            "http://evil.com@tauri.localhost/",
            "http://tauri.localhost@evil.com/",
            "http://user:pw@tauri.localhost/",
            "https://tauri.localhost:8443/",
            "tauri://localhost:8080/",
            "tauri://evil/",
            "http://127.0.0.1:8080/",
            "http://localhost:1420/",
            "http://[::1]:1420/",
        ] {
            assert!(!allowed(bad), "{bad} must be denied");
        }
    }

    #[test]
    fn forwarded_args_keep_only_valid_http_urls() {
        let argv = [
            "C:\\Program Files\\downdeck-desktop.exe",
            "--portable",
            "https://example.com/a.iso",
            "-h",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "not a url",
            "http://cdn.example.org/b.zip",
            "--url=https://example.com/c",
        ];
        assert_eq!(
            validate_forwarded_args(&argv),
            vec![
                "https://example.com/a.iso".to_owned(),
                "http://cdn.example.org/b.zip".to_owned()
            ]
        );
        let huge = format!("https://example.com/{}", "a".repeat(9000));
        assert_eq!(
            validate_forwarded_args(&["exe", huge.as_str()]),
            Vec::<String>::new()
        );
        assert_eq!(validate_forwarded_args::<&str>(&[]), Vec::<String>::new());
    }
}
