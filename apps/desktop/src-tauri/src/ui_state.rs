//! Schema-versioned `ui-state.json` persistence and monitor-validated window geometry.
//!
//! [`file_path`] says where the file lives. Writes are atomic (temp file + `sync_all` + rename). Geometry is
//! stored as a *logical* size plus a *physical* position and the scale factor it was captured at,
//! so it can be re-validated against whatever monitors are attached at the next launch.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use dm_platform::AppDirs;
use serde::{Deserialize, Serialize};

/// Current on-disk schema version. A file with any other version is ignored (defaults used).
pub const SCHEMA_VERSION: u32 = 1;
/// Name of the file.
pub const FILE_NAME: &str = "ui-state.json";

/// Path of the file: on Windows in the data folder of the daemon, elsewhere in Tauri's
/// `app_local_data_dir()`. In portable mode both are `./data/`.
///
/// On Windows, `app_local_data_dir()` is the folder of the WebView2 profile, which the uninstaller
/// deletes when the user ticks "Delete the application data".
#[must_use]
pub fn file_path(dirs: &AppDirs, app_local_data_dir: &Path) -> PathBuf {
    let dir = if cfg!(windows) {
        &dirs.root_dir
    } else {
        app_local_data_dir
    };
    dir.join(FILE_NAME)
}

/// Default window size in logical pixels (matches `docs/design/MASTER.md` section 4).
pub const DEFAULT_SIZE: (f64, f64) = (1100.0, 680.0);
/// Minimum window size in logical pixels.
pub const MIN_SIZE: (f64, f64) = (720.0, 480.0);
/// Minimum visible width/height (physical px) of a restored window on some attached monitor.
pub const MIN_VISIBLE_PX: i64 = 64;

/// Persisted window bounds: logical size, physical top-left, and capture-time scale factor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    pub x: i32,
    pub y: i32,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
    pub scale_factor: f64,
}

impl WindowGeometry {
    fn is_sane(&self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.scale_factor.is_finite()
            && self.width >= 1.0
            && self.height >= 1.0
            && self.scale_factor > 0.0
            && self.scale_factor <= 16.0
    }
}

/// Persisted theme preference.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

/// Persisted row-density preference (Default = `36 px`, Compact = `34 px`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DensityPref {
    #[default]
    Default,
    Compact,
}

/// Persisted column configuration entry (order = vec index).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ColumnPref {
    pub id: String,
    pub width: f64,
    pub visible: bool,
}

/// Persisted table sort setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SortPref {
    pub field: String,
    pub dir: String,
}

impl Default for SortPref {
    fn default() -> Self {
        Self {
            field: "createdAt".to_owned(),
            dir: "desc".to_owned(),
        }
    }
}

/// The columns of a new installation, as `defaultColumns` in `src/lib/types.ts` has them.
#[must_use]
pub fn default_columns() -> Vec<ColumnPref> {
    [
        ("select", 36.0, true),
        ("filename", 280.0, true),
        ("status", 184.0, true),
        ("speed", 92.0, true),
        ("eta", 88.0, true),
        ("size", 92.0, true),
        ("added", 104.0, true),
        ("category", 104.0, false),
        ("protocol", 76.0, false),
        ("destDir", 200.0, false),
    ]
    .into_iter()
    .map(|(id, width, visible)| ColumnPref {
        id: id.to_owned(),
        width,
        visible,
    })
    .collect()
}

/// UI preferences view returned to / updated by the WebView.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)]
pub struct UiPreferencesView {
    pub theme: ThemePref,
    pub density: DensityPref,
    pub sidebar_collapsed: bool,
    pub sidebar_width: f64,
    pub drawer_open: bool,
    pub drawer_height: f64,
    pub drawer_dock: String,
    pub drop_basket_enabled: bool,
    pub recent_commands: Vec<String>,
    pub columns: Vec<ColumnPref>,
    pub sort: SortPref,
    pub silent_mode: bool,
    pub clipboard_monitor: bool,
    pub media_player_path: Option<String>,
    /// The offer to pause on metered connections was made; it is made only once.
    pub metered_offer_seen: bool,
    /// The user closed the welcome card of the empty list.
    pub first_run_dismissed: bool,
    pub ask_where_to_save: bool,
    /// A window shows the progress of new downloads.
    pub show_progress: bool,
    /// That window closes by itself after its last download.
    pub close_progress_when_done: bool,
    /// The user has closed the start screen, which is shown once.
    pub welcome_seen: bool,
    /// Those that the user agreed to and that are not installed yet.
    pub helpers_wanted: Vec<String>,
}

/// Partial update patch for `update_ui_preferences`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UiPreferencesPatch {
    pub theme: Option<ThemePref>,
    pub density: Option<DensityPref>,
    pub sidebar_collapsed: Option<bool>,
    pub sidebar_width: Option<f64>,
    pub drawer_open: Option<bool>,
    pub drawer_height: Option<f64>,
    pub drawer_dock: Option<String>,
    pub drop_basket_enabled: Option<bool>,
    pub recent_commands: Option<Vec<String>>,
    pub columns: Option<Vec<ColumnPref>>,
    pub sort: Option<SortPref>,
    pub silent_mode: Option<bool>,
    pub clipboard_monitor: Option<bool>,
    pub media_player_path: Option<Option<String>>,
    pub metered_offer_seen: Option<bool>,
    pub first_run_dismissed: Option<bool>,
    pub ask_where_to_save: Option<bool>,
    pub show_progress: Option<bool>,
    pub close_progress_when_done: Option<bool>,
    pub welcome_seen: Option<bool>,
    pub helpers_wanted: Option<Vec<String>>,
}

/// Names of the helper programs that the daemon can install.
const HELPERS: [&str; 3] = ["yt-dlp", "deno", "ffmpeg"];

fn known_helpers<'a>(names: impl Iterator<Item = &'a str>) -> Vec<String> {
    let names: Vec<&str> = names.collect();
    HELPERS
        .into_iter()
        .filter(|h| names.contains(h))
        .map(str::to_owned)
        .collect()
}

fn default_sidebar_width() -> f64 {
    224.0
}

fn default_drawer_height() -> f64 {
    280.0
}

fn default_drawer_dock() -> String {
    "right".to_owned()
}

/// Everything the desktop shell remembers between launches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct UiState {
    pub schema_version: u32,
    pub window: Option<WindowGeometry>,
    pub silent_mode: bool,
    pub theme: ThemePref,
    pub density: DensityPref,
    pub sidebar_collapsed: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f64,
    pub drawer_open: bool,
    #[serde(default = "default_drawer_height")]
    pub drawer_height: f64,
    #[serde(default = "default_drawer_dock")]
    pub drawer_dock: String,
    pub drop_basket_enabled: bool,
    pub drop_basket_pos: Option<(i32, i32)>,
    pub recent_commands: Vec<String>,
    pub columns: Vec<ColumnPref>,
    pub sort: SortPref,
    #[serde(default)]
    pub clipboard_monitor: bool,
    #[serde(default)]
    pub media_player_path: Option<String>,
    #[serde(default)]
    pub metered_offer_seen: bool,
    #[serde(default)]
    pub first_run_dismissed: bool,
    /// Ask for the folder of each download that comes from the browser.
    pub ask_where_to_save: bool,
    pub show_progress: bool,
    pub close_progress_when_done: bool,
    /// Where the user left the progress window.
    pub progress_pos: Option<(i32, i32)>,
    #[serde(default)]
    pub welcome_seen: bool,
    #[serde(default)]
    pub helpers_wanted: Vec<String>,
    /// The user has been told once that Downdeck goes on when its window is closed.
    pub tray_hint_shown: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            window: None,
            silent_mode: false,
            theme: ThemePref::default(),
            density: DensityPref::default(),
            sidebar_collapsed: false,
            sidebar_width: default_sidebar_width(),
            drawer_open: false,
            drawer_height: default_drawer_height(),
            drawer_dock: default_drawer_dock(),
            drop_basket_enabled: false,
            drop_basket_pos: None,
            recent_commands: Vec::new(),
            columns: default_columns(),
            sort: SortPref::default(),
            clipboard_monitor: false,
            media_player_path: None,
            metered_offer_seen: false,
            first_run_dismissed: false,
            ask_where_to_save: true,
            show_progress: true,
            close_progress_when_done: false,
            progress_pos: None,
            welcome_seen: false,
            helpers_wanted: Vec::new(),
            tray_hint_shown: false,
        }
    }
}

/// Loads `path`, returning defaults for a missing, unreadable, corrupt, or other-version file.
#[must_use]
pub fn load(path: &Path) -> UiState {
    let Ok(raw) = fs::read_to_string(path) else {
        return UiState::default();
    };
    match serde_json::from_str::<UiState>(&raw) {
        Ok(state) if state.schema_version == SCHEMA_VERSION => state,
        _ => UiState::default(),
    }
}

/// Atomically writes `state` to `path` (temp file in the same directory, `sync_all`, rename).
pub fn save_atomic(path: &Path, state: &UiState) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_vec_pretty(state).map_err(io::Error::other)?;
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Work area of one attached monitor in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f64,
}

impl MonitorRect {
    fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
    fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
    fn logical_size(&self) -> (f64, f64) {
        let s = if self.scale_factor > 0.0 {
            self.scale_factor
        } else {
            1.0
        };
        (f64::from(self.width) / s, f64::from(self.height) / s)
    }
}

/// Where and how large to create the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Physical top-left; `None` = let the OS center it.
    pub position: Option<(i32, i32)>,
    /// Logical size.
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
}

fn clamp_logical(size: (f64, f64), area: Option<&MonitorRect>) -> (f64, f64) {
    let (max_w, max_h) = area.map_or((f64::MAX, f64::MAX), MonitorRect::logical_size);
    (
        size.0.clamp(MIN_SIZE.0, max_w.max(MIN_SIZE.0)),
        size.1.clamp(MIN_SIZE.1, max_h.max(MIN_SIZE.1)),
    )
}

fn centered_default(monitors: &[MonitorRect]) -> Placement {
    let (width, height) = clamp_logical(DEFAULT_SIZE, monitors.first());
    Placement {
        position: None,
        width,
        height,
        maximized: false,
    }
}

fn overlap(a_start: i64, a_end: i64, b_start: i64, b_end: i64) -> i64 {
    (a_end.min(b_end) - a_start.max(b_start)).max(0)
}

/// Inner size of the window that asks where to save, in logical pixels.
pub const SAVE_SIZE: (f64, f64) = (460.0, 330.0);
/// What the choice to extract an archive takes there.
pub const EXTRACT_HEIGHT: f64 = 66.0;

/// Width and height of the Drop Basket in logical pixels: a header, a hint and five downloads.
pub const BASKET_SIZE: (f64, f64) = (280.0, 184.0);

/// First inner size of the progress window, in logical pixels: one download that loads. The window then
/// follows the height of what it holds.
pub const PROGRESS_SIZE: (f64, f64) = (460.0, 292.0);
/// About what the title bar and the edges add. The window gets its exact place when it is there.
pub const PROGRESS_FRAME: (f64, f64) = (16.0, 39.0);
/// The heights that the progress window may have.
pub const PROGRESS_HEIGHTS: (f64, f64) = (140.0, 620.0);
/// Space between the progress window and the edges of the screen.
const CORNER_MARGIN: f64 = 12.0;

/// Puts a small window wholly on the monitor where the user left it. `None`: that place is gone. All
/// values are physical pixels.
#[must_use]
pub fn place_small(
    (x, y): (i32, i32),
    (width, height): (u32, u32),
    monitors: &[MonitorRect],
) -> Option<(i32, i32)> {
    let (left, top) = (i64::from(x), i64::from(y));
    let (width, height) = (i64::from(width), i64::from(height));
    let (_, monitor) = monitors
        .iter()
        .map(|m| {
            let w = overlap(left, left + width, i64::from(m.x), m.right());
            let h = overlap(top, top + height, i64::from(m.y), m.bottom());
            ((w, h), m)
        })
        .filter(|((w, h), _)| *w >= MIN_VISIBLE_PX && *h >= MIN_VISIBLE_PX)
        .max_by_key(|((w, h), _)| w * h)?;
    Some((
        keep_inside(left, width, i64::from(monitor.x), monitor.right()),
        keep_inside(top, height, i64::from(monitor.y), monitor.bottom()),
    ))
}

/// The start of something `size` long that begins at `at` and has to lie between `from` and `to`.
fn keep_inside(at: i64, size: i64, from: i64, to: i64) -> i32 {
    let inside = at.min(to - size).max(from);
    i32::try_from(inside).unwrap_or_default()
}

/// The lower right corner of a monitor, above the clock.
#[must_use]
pub fn corner((width, height): (u32, u32), monitor: &MonitorRect) -> (i32, i32) {
    #[allow(clippy::cast_possible_truncation)]
    let margin = (CORNER_MARGIN * monitor.scale_factor).round() as i64;
    let place = |to: i64, size: u32, from: i32| {
        let size = i64::from(size);
        keep_inside(to - margin - size, size, i64::from(from), to)
    };
    (
        place(monitor.right(), width, monitor.x),
        place(monitor.bottom(), height, monitor.y),
    )
}

/// The new top of a window whose height changes: in the lower half of the screen its lower edge stays
/// where it is, otherwise its upper edge.
#[must_use]
pub fn top_after_resize(top: i32, before: u32, after: u32, monitor: &MonitorRect) -> i32 {
    let (top, before, after) = (i64::from(top), i64::from(before), i64::from(after));
    let is_low = 2 * top + before > i64::from(monitor.y) + monitor.bottom();
    let wanted = if is_low { top + before - after } else { top };
    keep_inside(wanted, after, i64::from(monitor.y), monitor.bottom())
}

/// Validates saved geometry against the currently attached monitors (`monitors[0]` should be the
/// primary). Falls back to a centered default when nothing was saved, the saved rectangle does not
/// show at least [`MIN_VISIBLE_PX`] x [`MIN_VISIBLE_PX`] on any monitor (monitor removed,
/// resolution changed, corrupt values), and always clamps the size to the target work area.
#[must_use]
pub fn validate_geometry(saved: Option<&WindowGeometry>, monitors: &[MonitorRect]) -> Placement {
    let Some(geometry) = saved.filter(|g| g.is_sane()) else {
        return centered_default(monitors);
    };
    if monitors.is_empty() {
        return centered_default(monitors);
    }

    // Saved rectangle in physical pixels at capture-time scale.
    #[allow(clippy::cast_possible_truncation)]
    let (saved_w, saved_h) = (
        (geometry.width * geometry.scale_factor).round() as i64,
        (geometry.height * geometry.scale_factor).round() as i64,
    );
    let (left, top) = (i64::from(geometry.x), i64::from(geometry.y));
    let (right, bottom) = (left + saved_w, top + saved_h);

    let best = monitors
        .iter()
        .map(|m| {
            let w = overlap(left, right, i64::from(m.x), m.right());
            let h = overlap(top, bottom, i64::from(m.y), m.bottom());
            (w, h, m)
        })
        .filter(|(w, h, _)| *w >= MIN_VISIBLE_PX && *h >= MIN_VISIBLE_PX)
        .max_by_key(|(w, h, _)| w * h);

    let Some((_, _, monitor)) = best else {
        return centered_default(monitors);
    };

    let (width, height) = clamp_logical((geometry.width, geometry.height), Some(monitor));

    // Re-derive the physical size on the *target* monitor's scale and keep the whole window inside
    // its work area (mixed-DPI safe).
    #[allow(clippy::cast_possible_truncation)]
    let (phys_w, phys_h) = (
        (width * monitor.scale_factor).round() as i64,
        (height * monitor.scale_factor).round() as i64,
    );
    let max_x = (monitor.right() - phys_w).max(i64::from(monitor.x));
    let max_y = (monitor.bottom() - phys_h).max(i64::from(monitor.y));
    let x = i64::from(geometry.x).clamp(i64::from(monitor.x), max_x);
    let y = i64::from(geometry.y).clamp(i64::from(monitor.y), max_y);

    Placement {
        position: Some((
            i32::try_from(x).unwrap_or(monitor.x),
            i32::try_from(y).unwrap_or(monitor.y),
        )),
        width,
        height,
        maximized: geometry.maximized,
    }
}

/// Remembers the last *normal* (not minimized / maximized / fullscreen) bounds, because a
/// maximized window cannot report its restore rectangle.
#[derive(Debug, Default, Clone)]
pub struct GeometryTracker {
    normal: Option<WindowGeometry>,
    maximized: bool,
}

impl GeometryTracker {
    #[must_use]
    pub fn seeded(saved: Option<&WindowGeometry>) -> Self {
        Self {
            maximized: saved.is_some_and(|g| g.maximized),
            normal: saved.cloned(),
        }
    }

    /// Records normal-state bounds (logical size, physical position).
    pub fn record_normal(&mut self, x: i32, y: i32, width: f64, height: f64, scale_factor: f64) {
        let candidate = WindowGeometry {
            x,
            y,
            width,
            height,
            maximized: false,
            scale_factor,
        };
        if candidate.is_sane() {
            self.normal = Some(candidate);
        }
        self.maximized = false;
    }

    pub fn set_maximized(&mut self, maximized: bool) {
        self.maximized = maximized;
    }

    #[must_use]
    pub fn snapshot(&self) -> Option<WindowGeometry> {
        self.normal.clone().map(|mut g| {
            g.maximized = self.maximized;
            g
        })
    }
}

struct Inner {
    state: UiState,
    tracker: GeometryTracker,
}

/// Process-wide store: in-memory state plus its backing file.
pub struct UiStore {
    path: PathBuf,
    inner: Mutex<Inner>,
    /// Serializes disk writes so concurrent `persist()` calls never collide on `ui-state.json.tmp`.
    write_lock: Mutex<()>,
}

impl From<UiState> for UiPreferencesView {
    fn from(state: UiState) -> Self {
        Self {
            theme: state.theme,
            density: state.density,
            sidebar_collapsed: state.sidebar_collapsed,
            sidebar_width: state.sidebar_width,
            drawer_open: state.drawer_open,
            drawer_height: state.drawer_height,
            drawer_dock: state.drawer_dock,
            drop_basket_enabled: state.drop_basket_enabled,
            recent_commands: state.recent_commands,
            columns: if state.columns.is_empty() {
                default_columns()
            } else {
                state.columns
            },
            sort: state.sort,
            silent_mode: state.silent_mode,
            clipboard_monitor: state.clipboard_monitor,
            media_player_path: state.media_player_path,
            metered_offer_seen: state.metered_offer_seen,
            first_run_dismissed: state.first_run_dismissed,
            ask_where_to_save: state.ask_where_to_save,
            show_progress: state.show_progress,
            close_progress_when_done: state.close_progress_when_done,
            welcome_seen: state.welcome_seen,
            helpers_wanted: state.helpers_wanted,
        }
    }
}

impl UiStore {
    /// Loads (or defaults) the state stored at `path`.
    #[must_use]
    pub fn load(path: PathBuf) -> Self {
        let state = load(&path);
        let tracker = GeometryTracker::seeded(state.window.as_ref());
        Self {
            path,
            inner: Mutex::new(Inner { state, tracker }),
            write_lock: Mutex::new(()),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Saved geometry as last persisted/loaded (used to place a newly built window).
    #[must_use]
    pub fn saved_geometry(&self) -> Option<WindowGeometry> {
        self.inner.lock().ok().and_then(|g| g.state.window.clone())
    }

    #[must_use]
    pub fn silent_mode(&self) -> bool {
        self.inner.lock().is_ok_and(|g| g.state.silent_mode)
    }

    pub fn set_silent_mode(&self, value: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.silent_mode = value;
        }
    }

    #[must_use]
    pub fn clipboard_monitor(&self) -> bool {
        self.inner.lock().is_ok_and(|g| g.state.clipboard_monitor)
    }

    pub fn set_clipboard_monitor(&self, enabled: bool) -> io::Result<()> {
        if let Ok(mut g) = self.inner.lock() {
            g.state.clipboard_monitor = enabled;
        }
        self.persist()
    }

    #[must_use]
    pub fn media_player_path(&self) -> Option<String> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.state.media_player_path.clone())
    }

    #[must_use]
    pub fn drop_basket_enabled(&self) -> bool {
        self.inner.lock().is_ok_and(|g| g.state.drop_basket_enabled)
    }

    pub fn set_drop_basket_enabled(&self, enabled: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.drop_basket_enabled = enabled;
        }
    }

    /// `true` the first time only.
    pub fn take_tray_hint(&self) -> bool {
        self.inner
            .lock()
            .is_ok_and(|mut g| !std::mem::replace(&mut g.state.tray_hint_shown, true))
    }

    /// Silent mode never opens a window.
    #[must_use]
    pub fn asks_where_to_save(&self) -> bool {
        self.inner
            .lock()
            .is_ok_and(|g| g.state.ask_where_to_save && !g.state.silent_mode)
    }

    pub fn set_asks_where_to_save(&self, ask: bool) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.ask_where_to_save = ask;
        }
    }

    /// Silent mode never opens a window.
    #[must_use]
    pub fn shows_progress(&self) -> bool {
        self.inner
            .lock()
            .is_ok_and(|g| g.state.show_progress && !g.state.silent_mode)
    }

    #[must_use]
    pub fn closes_progress_when_done(&self) -> bool {
        self.inner
            .lock()
            .is_ok_and(|g| g.state.close_progress_when_done)
    }

    #[must_use]
    pub fn progress_pos(&self) -> Option<(i32, i32)> {
        self.inner.lock().ok().and_then(|g| g.state.progress_pos)
    }

    pub fn set_progress_pos(&self, pos: (i32, i32)) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.progress_pos = Some(pos);
        }
    }

    #[must_use]
    pub fn drop_basket_pos(&self) -> Option<(i32, i32)> {
        self.inner.lock().ok().and_then(|g| g.state.drop_basket_pos)
    }

    pub fn set_drop_basket_pos(&self, pos: Option<(i32, i32)>) {
        if let Ok(mut g) = self.inner.lock() {
            g.state.drop_basket_pos = pos;
        }
    }

    #[must_use]
    pub fn preferences(&self) -> UiPreferencesView {
        self.inner
            .lock()
            .map_or_else(|_| UiState::default(), |g| g.state.clone())
            .into()
    }

    /// Applies a validated partial preference update and persists atomically.
    pub fn apply_preferences_patch(
        &self,
        patch: UiPreferencesPatch,
    ) -> io::Result<UiPreferencesView> {
        let view = {
            let mut g = self
                .inner
                .lock()
                .map_err(|_| io::Error::other("ui state lock poisoned"))?;
            if let Some(t) = patch.theme {
                g.state.theme = t;
            }
            if let Some(d) = patch.density {
                g.state.density = d;
            }
            if let Some(c) = patch.sidebar_collapsed {
                g.state.sidebar_collapsed = c;
            }
            if let Some(w) = patch.sidebar_width
                && w.is_finite()
            {
                g.state.sidebar_width = w.clamp(160.0, 420.0);
            }
            if let Some(o) = patch.drawer_open {
                g.state.drawer_open = o;
            }
            if let Some(h) = patch.drawer_height
                && h.is_finite()
            {
                g.state.drawer_height = h.clamp(160.0, 640.0);
            }
            if let Some(dock) = patch.drawer_dock
                && matches!(dock.as_str(), "bottom" | "right")
            {
                g.state.drawer_dock = dock;
            }
            if let Some(b) = patch.drop_basket_enabled {
                g.state.drop_basket_enabled = b;
            }
            if let Some(cmds) = patch.recent_commands {
                g.state.recent_commands = cmds
                    .into_iter()
                    .filter(|s| !s.is_empty() && s.len() <= 64)
                    .take(10)
                    .collect();
            }
            if let Some(cols) = patch.columns {
                g.state.columns = cols
                    .into_iter()
                    .take(24)
                    .map(|mut col| {
                        col.width = if col.width.is_finite() {
                            col.width.clamp(32.0, 960.0)
                        } else {
                            96.0
                        };
                        col
                    })
                    .collect();
            }
            if let Some(sort) = patch.sort {
                let valid_dir = matches!(sort.dir.as_str(), "asc" | "desc");
                if valid_dir && sort.field.len() <= 32 {
                    g.state.sort = sort;
                }
            }
            if let Some(s) = patch.silent_mode {
                g.state.silent_mode = s;
            }
            if let Some(cb) = patch.clipboard_monitor {
                g.state.clipboard_monitor = cb;
            }
            if let Some(mp) = patch.media_player_path {
                g.state.media_player_path = mp.filter(|s| !s.trim().is_empty());
            }
            if let Some(seen) = patch.metered_offer_seen {
                g.state.metered_offer_seen = seen;
            }
            if let Some(dismissed) = patch.first_run_dismissed {
                g.state.first_run_dismissed = dismissed;
            }
            if let Some(ask) = patch.ask_where_to_save {
                g.state.ask_where_to_save = ask;
            }
            if let Some(show) = patch.show_progress {
                g.state.show_progress = show;
            }
            if let Some(close) = patch.close_progress_when_done {
                g.state.close_progress_when_done = close;
            }
            if let Some(asked) = patch.welcome_seen {
                g.state.welcome_seen = asked;
            }
            if let Some(names) = patch.helpers_wanted {
                g.state.helpers_wanted = known_helpers(names.iter().map(String::as_str));
            }
            g.state.clone().into()
        };
        self.persist()?;
        Ok(view)
    }

    /// Saves which helper programs the user agreed to in the installer, separated by spaces.
    pub fn accept_helper_choice(&self, names: &str) -> io::Result<()> {
        self.apply_preferences_patch(UiPreferencesPatch {
            helpers_wanted: Some(names.split_whitespace().map(str::to_owned).collect()),
            ..UiPreferencesPatch::default()
        })
        .map(|_| ())
    }

    /// Applies `f` to the geometry tracker.
    pub fn with_tracker<R>(&self, f: impl FnOnce(&mut GeometryTracker) -> R) -> Option<R> {
        self.inner.lock().ok().map(|mut g| f(&mut g.tracker))
    }

    /// Writes the current state (with the tracker's latest geometry) synchronously.
    ///
    /// Disk writes are serialized behind `write_lock` so concurrent callers cannot collide on
    /// the shared temp file (`ui-state.json.tmp`).
    pub fn persist(&self) -> io::Result<()> {
        let _write_guard = self
            .write_lock
            .lock()
            .map_err(|_| io::Error::other("ui state write lock poisoned"))?;
        let snapshot = {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| io::Error::other("ui state lock poisoned"))?;
            if let Some(geometry) = guard.tracker.snapshot() {
                guard.state.window = Some(geometry);
            }
            guard.state.clone()
        };
        save_atomic(&self.path, &snapshot)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn file_is_with_the_daemon_data_on_windows_and_in_the_tauri_folder_elsewhere() {
        let dir = TempDir::new().expect("tempdir");
        let dirs = dm_platform::resolve_app_dirs_with_env(Some(dir.path()), None, None)
            .expect("portable dirs");
        let tauri = dir.path().join("io.github.mfayize.downdeck");
        let expected = if cfg!(windows) {
            &dirs.root_dir
        } else {
            &tauri
        };
        assert_eq!(file_path(&dirs, &tauri), expected.join("ui-state.json"));
        // Portable mode: Tauri's folder is `./data/` too, on every system.
        assert_eq!(
            file_path(&dirs, &dirs.root_dir),
            dir.path().join("data").join("ui-state.json")
        );
    }

    fn monitor(x: i32, y: i32, w: u32, h: u32, scale: f64) -> MonitorRect {
        MonitorRect {
            x,
            y,
            width: w,
            height: h,
            scale_factor: scale,
        }
    }

    fn geo(x: i32, y: i32, w: f64, h: f64, scale: f64) -> WindowGeometry {
        WindowGeometry {
            x,
            y,
            width: w,
            height: h,
            maximized: false,
            scale_factor: scale,
        }
    }

    #[test]
    fn drop_basket_position_uses_its_real_size() {
        assert_eq!(BASKET_SIZE, (280.0, 184.0));
        let monitors = [monitor(0, 0, 1920, 1080, 1.0)];
        let place = |x, y| place_small((x, y), (280, 184), &monitors);
        // At least 64 pixels must have been visible: 184 - 64 above, 280 - 64 to the left.
        assert_eq!(place(100, -120), Some((100, 0)));
        assert_eq!(place(-216, 100), Some((0, 100)));
        assert_eq!(place(100, -121), None);
        assert_eq!(place(-217, 100), None);
        // At the edge of the screen it stays where the user put it.
        assert_eq!(place(1640, 896), Some((1640, 896)));
        assert_eq!(place(1700, 1000), Some((1640, 896)));
    }

    #[test]
    fn progress_window_starts_above_the_clock_and_keeps_its_lower_edge() {
        let work = monitor(0, 0, 1920, 1040, 1.0);
        let large = monitor(1920, 0, 3840, 2080, 2.0);
        assert_eq!(corner((476, 331), &work), (1432, 697));
        assert_eq!(corner((952, 662), &large), (4784, 1394));
        // The place on a monitor that is gone.
        assert_eq!(place_small((4784, 1394), (952, 662), &[work]), None);

        // Low on the screen it grows upwards, high on the screen downwards.
        assert_eq!(top_after_resize(697, 331, 431, &work), 597);
        assert_eq!(top_after_resize(597, 431, 331, &work), 697);
        assert_eq!(top_after_resize(100, 331, 431, &work), 100);
        // It never leaves the screen, and a window that is too high shows its upper edge.
        assert_eq!(top_after_resize(300, 331, 900, &work), 140);
        assert_eq!(top_after_resize(300, 331, 2000, &work), 0);
    }

    #[test]
    fn progress_is_shown_unless_switched_off_or_silent() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        // The file of an older version.
        let mut older = serde_json::to_value(UiState::default()).expect("state");
        let fields = older.as_object_mut().expect("object");
        for new in ["show_progress", "close_progress_when_done", "progress_pos"] {
            assert!(fields.remove(new).is_some(), "{new}");
        }
        fs::write(&path, older.to_string()).expect("write");
        let store = UiStore::load(path.clone());
        assert!(store.shows_progress());
        assert!(!store.closes_progress_when_done());
        store.set_silent_mode(true);
        assert!(!store.shows_progress());
        store.set_silent_mode(false);

        store.set_progress_pos((12, 34));
        let change = r#"{"showProgress":false,"closeProgressWhenDone":true}"#;
        let view = store
            .apply_preferences_patch(serde_json::from_str(change).expect("change"))
            .expect("saved");
        assert!(!view.show_progress && view.close_progress_when_done);
        let again = UiStore::load(path);
        assert!(!again.shows_progress() && again.closes_progress_when_done());
        assert_eq!(again.progress_pos(), Some((12, 34)));
    }

    #[test]
    fn browser_downloads_are_asked_about_unless_switched_off_or_silent() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        let mut old = serde_json::to_value(UiState::default()).expect("json");
        old.as_object_mut()
            .expect("object")
            .remove("ask_where_to_save")
            .expect("saved under this name");
        std::fs::write(&path, old.to_string()).expect("write");
        let store = UiStore::load(path.clone());
        assert!(
            store.asks_where_to_save(),
            "on for a file of an older version"
        );
        store.set_silent_mode(true);
        assert!(!store.asks_where_to_save());
        store.set_silent_mode(false);
        let off = serde_json::from_str(r#"{"askWhereToSave":false}"#).expect("change");
        assert!(
            !store
                .apply_preferences_patch(off)
                .expect("apply")
                .ask_where_to_save
        );
        assert!(!UiStore::load(path).asks_where_to_save());
    }

    #[test]
    fn one_time_notices_are_remembered_and_absent_in_older_files() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        let mut old = serde_json::to_value(UiState::default()).expect("json");
        for name in ["metered_offer_seen", "first_run_dismissed"] {
            old.as_object_mut()
                .expect("object")
                .remove(name)
                .expect("saved under this name");
        }
        std::fs::write(&path, old.to_string()).expect("write");

        let store = UiStore::load(path.clone());
        let shown = store.preferences();
        assert!(!shown.metered_offer_seen && !shown.first_run_dismissed);
        for (change, expected) in [
            (r#"{"meteredOfferSeen":true}"#, (true, false)),
            (r#"{"firstRunDismissed":true}"#, (true, true)),
        ] {
            let change = serde_json::from_str(change).expect("change");
            store.apply_preferences_patch(change).expect("apply");
            let saved = UiStore::load(path.clone()).preferences();
            assert_eq!(
                (saved.metered_offer_seen, saved.first_run_dismissed),
                expected
            );
        }
    }

    #[test]
    fn round_trips_atomically_without_leftover_temp_file() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join("nested").join(FILE_NAME);
        let state = UiState {
            window: Some(geo(10, 20, 1000.0, 700.0, 1.25)),
            silent_mode: true,
            ..UiState::default()
        };
        save_atomic(&path, &state).expect("save");
        assert_eq!(load(&path), state);
        assert!(!path.with_extension("json.tmp").exists());
        // Overwrite works (rename over an existing file).
        save_atomic(&path, &UiState::default()).expect("overwrite");
        assert_eq!(load(&path), UiState::default());
    }

    #[test]
    fn corrupt_missing_or_other_version_files_yield_defaults() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        assert_eq!(load(&path), UiState::default());
        fs::write(&path, b"{ not json").expect("write");
        assert_eq!(load(&path), UiState::default());
        fs::write(&path, br#"{"schema_version": 99, "silent_mode": true}"#).expect("write");
        assert_eq!(load(&path), UiState::default());
        // Unknown extra fields from a newer minor are tolerated at the same version.
        fs::write(
            &path,
            br#"{"schema_version": 1, "silent_mode": true, "future": 1}"#,
        )
        .expect("write");
        assert!(load(&path).silent_mode);
    }

    #[test]
    fn no_saved_geometry_centers_default_clamped_to_primary() {
        let p = validate_geometry(None, &[monitor(0, 0, 1366, 768, 1.0)]);
        assert_eq!(p.position, None);
        assert!((p.width - 1100.0).abs() < f64::EPSILON);
        // Small primary work area clamps the default size.
        let p = validate_geometry(None, &[monitor(0, 0, 800, 600, 1.0)]);
        assert!((p.width - 800.0).abs() < f64::EPSILON && (p.height - 600.0).abs() < f64::EPSILON);
    }

    #[test]
    fn saved_geometry_on_attached_monitor_is_kept() {
        let m = [monitor(0, 0, 1920, 1080, 1.0)];
        let p = validate_geometry(Some(&geo(100, 80, 1100.0, 680.0, 1.0)), &m);
        assert_eq!(p.position, Some((100, 80)));
        assert!((p.width - 1100.0).abs() < f64::EPSILON);
        assert!(!p.maximized);
        let mut g = geo(100, 80, 1100.0, 680.0, 1.0);
        g.maximized = true;
        assert!(validate_geometry(Some(&g), &m).maximized);
    }

    #[test]
    fn fully_off_screen_or_removed_monitor_falls_back_to_centered_primary() {
        let m = [monitor(0, 0, 1920, 1080, 1.0)];
        // Was on a second monitor to the right that is no longer attached.
        let p = validate_geometry(Some(&geo(2400, 100, 1100.0, 680.0, 1.0)), &m);
        assert_eq!(p.position, None);
        // Wildly off-screen coordinates (e.g. Windows minimized sentinel -32000).
        let p = validate_geometry(Some(&geo(-32000, -32000, 1100.0, 680.0, 1.0)), &m);
        assert_eq!(p.position, None);
        // Less than 64 px visible on both axes.
        let p = validate_geometry(Some(&geo(1900, 1070, 1100.0, 680.0, 1.0)), &m);
        assert_eq!(p.position, None);
        // No monitors reported at all.
        assert_eq!(
            validate_geometry(Some(&geo(0, 0, 1100.0, 680.0, 1.0)), &[]).position,
            None
        );
    }

    #[test]
    fn partially_visible_window_is_pulled_fully_inside_the_work_area() {
        let m = [monitor(0, 0, 1920, 1080, 1.0)];
        let p = validate_geometry(Some(&geo(1500, 700, 1100.0, 680.0, 1.0)), &m);
        assert_eq!(p.position, Some((820, 400)));
    }

    #[test]
    fn oversized_window_is_clamped_to_the_monitor_and_minimum() {
        let m = [monitor(0, 0, 1280, 720, 1.0)];
        let p = validate_geometry(Some(&geo(0, 0, 4000.0, 3000.0, 1.0)), &m);
        assert!((p.width - 1280.0).abs() < f64::EPSILON && (p.height - 720.0).abs() < f64::EPSILON);
        assert_eq!(p.position, Some((0, 0)));
        // Tiny saved size is raised to the minimum.
        let p = validate_geometry(Some(&geo(10, 10, 100.0, 100.0, 1.0)), &m);
        assert!((p.width - 720.0).abs() < f64::EPSILON && (p.height - 480.0).abs() < f64::EPSILON);
    }

    #[test]
    fn mixed_dpi_uses_the_target_monitors_scale_factor() {
        // Saved on a 200% monitor at x=1920 (logical 1100x680 -> 2200x1360 physical).
        let hidpi_then = geo(1920, 0, 1100.0, 680.0, 2.0);
        // Same layout still attached: position kept, logical size kept.
        let both = [
            monitor(0, 0, 1920, 1080, 1.0),
            monitor(1920, 0, 3840, 2160, 2.0),
        ];
        let p = validate_geometry(Some(&hidpi_then), &both);
        assert_eq!(p.position, Some((1920, 0)));
        assert!((p.width - 1100.0).abs() < f64::EPSILON);

        // Monitor replaced by a 150% 2560x1440 panel at the same origin: the 1100x680 logical
        // window is 1650x1020 physical there and must still fit inside it.
        let replaced = [
            monitor(0, 0, 1920, 1080, 1.0),
            monitor(1920, 0, 2560, 1440, 1.5),
        ];
        let p = validate_geometry(Some(&hidpi_then), &replaced);
        assert_eq!(p.position, Some((1920, 0)));
        assert!((p.width - 1100.0).abs() < f64::EPSILON);

        // Replaced by a small 100% panel: size clamps to its logical work area.
        let small = [
            monitor(0, 0, 1920, 1080, 1.0),
            monitor(1920, 0, 1024, 600, 1.0),
        ];
        let p = validate_geometry(Some(&hidpi_then), &small);
        assert!((p.width - 1024.0).abs() < f64::EPSILON && (p.height - 600.0).abs() < f64::EPSILON);
        assert_eq!(p.position, Some((1920, 0)));
    }

    #[test]
    fn insane_saved_values_are_ignored() {
        let m = [monitor(0, 0, 1920, 1080, 1.0)];
        for bad in [
            geo(0, 0, f64::NAN, 680.0, 1.0),
            geo(0, 0, 1100.0, 680.0, 0.0),
            geo(0, 0, -5.0, 680.0, 1.0),
            geo(0, 0, 1100.0, 680.0, f64::INFINITY),
        ] {
            assert_eq!(validate_geometry(Some(&bad), &m).position, None);
        }
    }

    #[test]
    fn tracker_keeps_last_normal_bounds_while_maximized() {
        let mut t = GeometryTracker::default();
        assert_eq!(t.snapshot(), None);
        t.record_normal(50, 60, 1000.0, 700.0, 1.0);
        t.set_maximized(true);
        let g = t.snapshot().expect("snapshot");
        assert!(g.maximized);
        assert_eq!((g.x, g.y), (50, 60));
        t.record_normal(70, 80, 900.0, 600.0, 1.0);
        assert!(!t.snapshot().expect("snapshot").maximized);
    }

    #[test]
    fn store_persists_tracker_geometry_and_silent_mode() {
        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        let store = UiStore::load(path.clone());
        store.with_tracker(|t| t.record_normal(5, 6, 1000.0, 650.0, 1.5));
        store.set_silent_mode(true);
        store.persist().expect("persist");

        let reloaded = UiStore::load(path);
        assert!(reloaded.silent_mode());
        let g = reloaded.saved_geometry().expect("geometry");
        assert_eq!((g.x, g.y), (5, 6));
        assert!((g.scale_factor - 1.5).abs() < f64::EPSILON);
    }

    #[test]
    fn concurrent_persists_never_collide_on_temp_file() {
        use std::sync::Arc;
        use std::thread;

        let dir = TempDir::new().expect("tempdir");
        let path = dir.path().join(FILE_NAME);
        let store = Arc::new(UiStore::load(path.clone()));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let s = Arc::clone(&store);
                thread::spawn(move || {
                    for j in 0..15 {
                        s.set_silent_mode((i + j) % 2 == 0);
                        s.persist().expect("concurrent persist must succeed");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("thread join");
        }
        assert!(!path.with_extension("json.tmp").exists());
        let reloaded = load(&path);
        assert_eq!(reloaded.schema_version, SCHEMA_VERSION);
    }
}
