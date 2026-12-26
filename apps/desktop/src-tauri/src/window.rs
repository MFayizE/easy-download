//! Main-window construction, navigation hardening, geometry restore, and single-instance argv
//! handling. Both first launch and tray restore go through [`create_main_window`], so the
//! hardening (`on_navigation`, `on_new_window`) can never be skipped on one path.

use std::sync::Mutex;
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
    BASKET_SIZE, EXTRACT_HEIGHT, MonitorRect, PROGRESS_FRAME, PROGRESS_HEIGHTS, PROGRESS_SIZE,
    SAVE_SIZE, corner, place_small, top_after_resize, validate_geometry,
};
use crate::validate::validate_url;

/// Label of the single main window (`tauri.conf.json` sets `"create": false`).
pub const MAIN_LABEL: &str = "main";
/// Label of the optional on-demand floating Drop Basket window (destroyed when disabled).
pub const BASKET_LABEL: &str = "drop-basket";
/// Label of the window that asks where to save browser downloads.
pub const SAVE_LABEL: &str = "save";
/// Label of the window that shows the progress of new downloads.
pub const PROGRESS_LABEL: &str = "progress";
/// Start in the tray. The browser connector starts the app this way.
pub const BACKGROUND_FLAG: &str = "--background";
/// Two downloads that come together must not both create the same window.
static CREATING: Mutex<()> = Mutex::new(());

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
            bridge.set_main_visible(true);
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
        bridge.set_main_visible(!minimized);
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
            bridge.set_main_visible(false);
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

    let builder = WebviewWindowBuilder::new(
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

    let saved = app
        .try_state::<AppState>()
        .and_then(|s| s.ui.drop_basket_pos());
    let window = builder.build()?;
    put_back(&window, saved);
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

/// Moves a small window to where the user left it, if that place is still there.
fn put_back<R: Runtime>(window: &WebviewWindow<R>, saved: Option<(i32, i32)>) -> bool {
    let Ok(size) = window.outer_size() else {
        return false;
    };
    let monitors = monitor_rects(window.app_handle());
    let place = saved.and_then(|at| place_small(at, (size.width, size.height), &monitors));
    place.is_some_and(|(x, y)| window.set_position(PhysicalPosition::new(x, y)).is_ok())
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

/// Shows the window that asks where to save browser downloads, above the browser. Its close button
/// cancels them.
pub fn create_save_window<R: Runtime>(app: &AppHandle<R>, archive: bool) -> tauri::Result<()> {
    let height = SAVE_SIZE.1 + if archive { EXTRACT_HEIGHT } else { 0.0 };
    let _one = CREATING.lock();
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
    window.on_window_event(move |event| match event {
        // Only the user sends this. The end of the application keeps the downloads.
        WindowEvent::CloseRequested { .. } => crate::save_prompt::refuse(&handle),
        WindowEvent::Destroyed => {
            if let Some(state) = handle.try_state::<AppState>() {
                crate::progress_window::follow(&handle, state.save_prompt.clear());
            }
        }
        _ => {}
    });
    window.show()?;
    let _ = window.set_focus();
    Ok(())
}

pub fn progress_window<R: Runtime>(app: &AppHandle<R>) -> Option<WebviewWindow<R>> {
    app.get_webview_window(PROGRESS_LABEL)
}

/// Shows the window with the progress of new downloads: above the other windows, but the focus stays
/// where the user types.
pub fn create_progress_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let _one = CREATING.lock();
    if progress_window(app).is_some() {
        return Ok(());
    }
    let Some(state) = app.try_state::<AppState>() else {
        return Ok(());
    };
    let monitors = monitor_rects(app);
    let place = |size| {
        let left = state.ui.progress_pos();
        left.and_then(|at| place_small(at, size, &monitors))
            .or_else(|| monitors.first().map(|monitor| corner(size, monitor)))
    };
    let page = WebviewUrl::App("progress.html".into());
    // It is visible from the start, because a later `show` would give it the focus.
    let mut builder = WebviewWindowBuilder::new(app, PROGRESS_LABEL, page)
        .title("Downloading")
        .inner_size(PROGRESS_SIZE.0, PROGRESS_SIZE.1)
        .min_inner_size(PROGRESS_SIZE.0, PROGRESS_HEIGHTS.0)
        .maximizable(false)
        .focused(false)
        // Windows has a way of its own, see `raise_progress_window`.
        .always_on_top(cfg!(not(windows)))
        .on_navigation(is_allowed_navigation)
        .on_new_window(|_url, _features| NewWindowResponse::Deny);
    let scale = monitors.first().map_or(1.0, |m| m.scale_factor);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let about = |inner: f64, frame: f64| ((inner + frame) * scale).round() as u32;
    let size = (
        about(PROGRESS_SIZE.0, PROGRESS_FRAME.0),
        about(PROGRESS_SIZE.1, PROGRESS_FRAME.1),
    );
    if let Some((x, y)) = place(size) {
        builder = builder.position(f64::from(x) / scale, f64::from(y) / scale);
    }
    let window = builder.build()?;
    // Now the real size is known.
    if let Ok(size) = window.outer_size()
        && let Some((x, y)) = place((size.width, size.height))
    {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
    #[cfg(windows)]
    if let Ok(handle) = window.hwnd() {
        state
            .progress_handle
            .store(handle.0 as isize, Ordering::SeqCst);
    }
    let handle = app.clone();
    window.on_window_event(move |event| on_progress_window_event(&handle, event));
    watch_progress(app, true);
    raise_progress_window(app);
    Ok(())
}

fn on_progress_window_event<R: Runtime>(app: &AppHandle<R>, event: &WindowEvent) {
    match event {
        WindowEvent::Moved(at) => {
            // A minimized window is far outside of the screen.
            if let Some(state) = app.try_state::<AppState>()
                && let Some(window) = progress_window(app)
                && !window.is_minimized().unwrap_or(true)
            {
                state.ui.set_progress_pos((at.x, at.y));
            }
        }
        WindowEvent::Resized(_) => {
            if let Some(window) = progress_window(app) {
                watch_progress(app, !window.is_minimized().unwrap_or(false));
            }
        }
        WindowEvent::CloseRequested { .. } => {
            if app.get_webview_window(MAIN_LABEL).is_none() && tray_available(app) {
                say_once_that_it_goes_on(app);
            }
        }
        WindowEvent::Destroyed => {
            watch_progress(app, false);
            if let Some(state) = app.try_state::<AppState>() {
                state.progress_window.closed();
                state.progress_handle.store(0, Ordering::SeqCst);
                state.inspect(PROGRESS_LABEL, None);
                let _ = state.ui.persist();
            }
        }
        _ => {}
    }
}

fn watch_progress<R: Runtime>(app: &AppHandle<R>, visible: bool) {
    if let Some(state) = app.try_state::<AppState>()
        && let Ok(guard) = state.bridge.lock()
        && let Some(bridge) = guard.as_ref()
    {
        bridge.set_progress_visible(visible);
    }
}

/// Brings the open window above the others, without the focus. A minimized one stays in the task bar.
pub fn raise_progress_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = progress_window(app)
        && !window.is_minimized().unwrap_or(true)
    {
        // On Windows, each change of `always_on_top` would activate the window.
        #[cfg(windows)]
        if let Ok(handle) = window.hwnd() {
            dm_platform::raise_without_focus(handle.0 as isize);
        }
        #[cfg(not(windows))]
        {
            let _ = window.set_always_on_top(true);
            let _ = window.set_always_on_top(false);
        }
    }
}

/// Gives the window the height of what it holds. Its width belongs to the user.
pub fn fit_progress_window<R: Runtime>(
    window: &WebviewWindow<R>,
    height: f64,
) -> tauri::Result<()> {
    if !height.is_finite() || window.is_minimized()? {
        return Ok(());
    }
    let scale = window.scale_factor()?;
    let inner = window.inner_size()?.to_logical::<f64>(scale);
    let (outer, at) = (window.outer_size()?, window.outer_position()?);
    let height = height.ceil().clamp(PROGRESS_HEIGHTS.0, PROGRESS_HEIGHTS.1);
    if (inner.height - height).abs() < 1.0 {
        return Ok(());
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let after = (f64::from(outer.height) + (height - inner.height) * scale).round() as u32;
    let monitors = monitor_rects(window.app_handle());
    let here = monitors.iter().find(|m| {
        let x = i64::from(at.x) + i64::from(outer.width / 2);
        (i64::from(m.x)..i64::from(m.x) + i64::from(m.width)).contains(&x)
    });
    let top = here.map_or(at.y, |m| top_after_resize(at.y, outer.height, after, m));
    // The lower edge first moves up or stays, so that the window never hangs over the task bar.
    if top < at.y {
        window.set_position(PhysicalPosition::new(at.x, top))?;
    }
    window.set_size(LogicalSize::new(inner.width, height))?;
    if top > at.y {
        window.set_position(PhysicalPosition::new(at.x, top))?;
    }
    Ok(())
}

pub fn destroy_progress_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = progress_window(app) {
        let _ = app.run_on_main_thread(move || {
            // On macOS and Linux the bar belongs to the whole app.
            let _ = window.set_progress_bar(crate::progress_window::task_bar(
                None,
                crate::progress_window::Standing::Done,
            ));
            let _ = window.destroy();
        });
    }
}

/// Whether the user looks at the progress window, which then says itself how a download ended.
pub fn user_looks_at_progress<R: Runtime>(app: &AppHandle<R>, state: &AppState) -> bool {
    #[cfg(windows)]
    let looks = {
        let _ = app;
        dm_platform::is_foreground_window(state.progress_handle.load(Ordering::SeqCst))
    };
    #[cfg(not(windows))]
    let looks = {
        let _ = state;
        progress_window(app).is_some_and(|window| window.is_focused().unwrap_or(false))
    };
    looks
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
