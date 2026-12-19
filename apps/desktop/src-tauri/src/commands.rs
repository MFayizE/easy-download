//! Typed, validated Tauri command surface (WebView -> Rust).
//!
//! Every command takes a `deny_unknown_fields` argument struct, validates it ([`crate::validate`]),
//! and returns a purpose-built view model. The WebView never receives the bearer token,
//! `Authorization`, pipe names, socket paths, or arbitrary daemon routes. Command logic lives in
//! `*_impl` functions over [`Supervisor`] so it is testable without a Tauri runtime.

// Tauri's `#[tauri::command]` extractors (`State`, `AppHandle`) must be taken by value.
#![allow(clippy::needless_pass_by_value)]

use std::collections::BTreeMap;

use dm_ipc::IpcError;
use dm_protocol::v1::{
    CancelRequest, DownloadState, DownloadStatsResponse, DownloadSummary, EnqueueRequest,
    FilePresence, HealthResponse, ResumeRequest, SearchResponse,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime, State};
use tauri_plugin_dialog::DialogExt;

use crate::daemon::{ConnectionState, Supervisor, public_reason};
use crate::state::{AppState, PortableInfo};
use crate::ui_state::{UiPreferencesPatch, UiPreferencesView};
use crate::validate::{
    ValidationError, validate_display_path, validate_download_id, validate_limit,
    validate_small_string, validate_url,
};

/// Error returned to the WebView. Messages are sanitized: never a path, pipe, or token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum CommandError {
    Validation {
        message: String,
    },
    DaemonUnavailable {
        message: String,
    },
    Unauthorized {
        message: String,
    },
    Api {
        status: u16,
        code: String,
        message: String,
        retryable: bool,
    },
    Internal {
        message: String,
    },
}

impl From<ValidationError> for CommandError {
    fn from(err: ValidationError) -> Self {
        Self::Validation {
            message: err.to_string(),
        }
    }
}

impl CommandError {
    fn from_ipc(err: &IpcError) -> Self {
        match err {
            IpcError::DaemonUnavailable(_) | IpcError::Io(_) => Self::DaemonUnavailable {
                message: public_reason(err),
            },
            IpcError::Unauthorized(_) => Self::Unauthorized {
                message: public_reason(err),
            },
            IpcError::Api {
                status,
                code,
                message,
                retryable,
            } => Self::Api {
                status: *status,
                code: format!("{code:?}"),
                message: message.chars().take(512).collect(),
                retryable: *retryable,
            },
            IpcError::Protocol(_) | IpcError::Platform(_) => Self::Internal {
                message: public_reason(err),
            },
        }
    }

    fn not_connected() -> Self {
        Self::DaemonUnavailable {
            message: "The download daemon is not connected.".to_owned(),
        }
    }
}

/// Runs `f` with the live client; a lost/unauthorized daemon flips the supervisor to
/// `Disconnected` (UI shows the banner) instead of leaving stale `Connected` state.
async fn with_client<T, F, Fut>(sup: &Supervisor, f: F) -> Result<T, CommandError>
where
    F: FnOnce(dm_ipc::IpcClient) -> Fut,
    Fut: std::future::Future<Output = Result<T, IpcError>>,
{
    let client = sup.client().ok_or_else(CommandError::not_connected)?;
    match f(client).await {
        Ok(value) => Ok(value),
        Err(err) => {
            if matches!(
                err,
                IpcError::DaemonUnavailable(_) | IpcError::Unauthorized(_) | IpcError::Io(_)
            ) {
                sup.mark_disconnected(public_reason(&err));
            }
            Err(CommandError::from_ipc(&err))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// View models & argument structs
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthView {
    pub api_version: u32,
    pub daemon_version: String,
    pub portable: bool,
    pub uptime_ms: u64,
    pub active_downloads: u32,
}

impl From<HealthResponse> for HealthView {
    fn from(h: HealthResponse) -> Self {
        Self {
            api_version: h.api_version,
            daemon_version: h.daemon_version,
            portable: h.portable,
            uptime_ms: h.uptime_ms,
            active_downloads: h.active_downloads,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsView {
    pub counts_by_state: BTreeMap<String, u64>,
    pub counts_by_category: BTreeMap<String, u64>,
    pub global_bps: u64,
    pub active: u64,
    pub queued: u64,
}

impl From<DownloadStatsResponse> for StatsView {
    fn from(s: DownloadStatsResponse) -> Self {
        Self {
            counts_by_state: s.counts_by_state,
            counts_by_category: s.counts_by_category,
            global_bps: s.global_bps,
            active: s.active,
            queued: s.queued,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SearchHistoryArgs {
    pub query: String,
    pub presence: Option<FilePresence>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHistoryView {
    pub items: Vec<DownloadRow>,
    pub total_estimate: u64,
    pub elapsed_ms: u64,
}

impl From<SearchResponse> for SearchHistoryView {
    fn from(r: SearchResponse) -> Self {
        Self {
            items: r.items.into_iter().map(DownloadRow::from).collect(),
            total_estimate: r.total_estimate,
            elapsed_ms: r.elapsed_ms,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CancelArgs {
    pub id: String,
    pub delete_partial: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRow {
    pub id: String,
    pub state: DownloadState,
    pub url: String,
    pub filename: String,
    pub dest_dir: String,
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub category: String,
    pub file_presence: FilePresence,
    pub error_code: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub completed_at: Option<i64>,
}

impl From<DownloadSummary> for DownloadRow {
    fn from(s: DownloadSummary) -> Self {
        Self {
            id: s.id,
            state: s.state,
            url: s.original_url,
            filename: s.filename,
            dest_dir: s.dest_dir,
            total_bytes: s.total_bytes,
            downloaded_bytes: s.downloaded_bytes,
            category: s.category,
            file_presence: s.file_presence,
            error_code: s.error_code.map(|c| format!("{c:?}")),
            created_at: s.created_at,
            updated_at: s.updated_at,
            completed_at: s.completed_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadListView {
    pub items: Vec<DownloadRow>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ListDownloadsArgs {
    pub state: Option<DownloadState>,
    pub category: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AddUrlArgs {
    pub url: String,
    pub dest_dir: Option<String>,
    pub start_paused: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddUrlResult {
    pub id: String,
    pub state: DownloadState,
    pub duplicate_of: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct IdArgs {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ResumeArgs {
    pub id: String,
    pub restart_from_zero: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BulkResult {
    pub affected: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickDirectoryResult {
    /// Display string only; the daemon validates it when the download is enqueued.
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableStatus {
    pub portable: bool,
    pub data_dir: Option<String>,
    pub daemon_portable: Option<bool>,
    /// The shell and the connected daemon disagree about portable vs standard mode.
    pub mode_mismatch: bool,
    pub platform: &'static str,
    /// macOS WKWebView ignores custom data directories (ADR-005): portable mode relocates the
    /// daemon DB/config/logs and `ui-state.json`, **not** WebKit's own cache.
    pub webview_cache_caveat: bool,
    pub caveat: Option<String>,
}

pub const MACOS_WEBKIT_CAVEAT: &str = "Portable mode keeps the daemon database, config, logs and window state in ./data/, \
but macOS WKWebView stores its own web cache in the OS location and cannot be relocated.";

/// Builds the portable-status view (pure; `is_macos` injected for tests).
#[must_use]
pub fn portable_status(
    info: &PortableInfo,
    conn: &ConnectionState,
    is_macos: bool,
) -> PortableStatus {
    let daemon_portable = match conn {
        ConnectionState::Connected { portable, .. } => Some(*portable),
        _ => None,
    };
    let caveat_applies = info.portable && is_macos;
    PortableStatus {
        portable: info.portable,
        data_dir: info.data_dir.clone(),
        daemon_portable,
        mode_mismatch: daemon_portable.is_some_and(|d| d != info.portable),
        platform: std::env::consts::OS,
        webview_cache_caveat: caveat_applies,
        caveat: caveat_applies.then(|| MACOS_WEBKIT_CAVEAT.to_owned()),
    }
}

// ---------------------------------------------------------------------------------------------
// Testable implementations
// ---------------------------------------------------------------------------------------------

pub async fn health_impl(sup: &Supervisor) -> Result<HealthView, CommandError> {
    with_client(sup, |c| async move { c.health().await })
        .await
        .map(HealthView::from)
}

pub async fn stats_impl(sup: &Supervisor) -> Result<StatsView, CommandError> {
    with_client(sup, |c| async move { c.stats().await })
        .await
        .map(StatsView::from)
}

pub async fn search_history_impl(
    sup: &Supervisor,
    args: SearchHistoryArgs,
) -> Result<SearchHistoryView, CommandError> {
    if args.query.len() > 512 {
        return Err(CommandError::Validation {
            message: "search query exceeds 512 bytes".to_owned(),
        });
    }
    let limit = args.limit.map(|l| l.clamp(1, 200));
    let offset = args.offset;
    let presence = args.presence;
    let query = args.query;
    with_client(sup, |c| async move {
        c.search_history(&query, presence, limit, offset).await
    })
    .await
    .map(SearchHistoryView::from)
}

pub async fn cancel_impl(sup: &Supervisor, args: CancelArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let req = CancelRequest {
        delete_partial: args.delete_partial.unwrap_or(true),
    };
    with_client(sup, |c| async move { c.cancel(&id, req).await }).await
}

pub async fn delete_impl(sup: &Supervisor, args: IdArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.delete_download(&id).await }).await
}

pub async fn list_downloads_impl(
    sup: &Supervisor,
    args: ListDownloadsArgs,
) -> Result<DownloadListView, CommandError> {
    let category = args
        .category
        .as_deref()
        .map(|c| validate_small_string("category", c))
        .transpose()?;
    let cursor = args
        .cursor
        .as_deref()
        .map(|c| validate_small_string("cursor", c))
        .transpose()?;
    let limit = args.limit.map(validate_limit).transpose()?;
    let state = args.state;
    let page = with_client(sup, |c| async move {
        c.list_downloads(state, category.as_deref(), limit, cursor.as_deref())
            .await
    })
    .await?;
    Ok(DownloadListView {
        items: page.items.into_iter().map(DownloadRow::from).collect(),
        next_cursor: page.next_cursor,
    })
}

pub async fn add_url_impl(
    sup: &Supervisor,
    args: AddUrlArgs,
) -> Result<AddUrlResult, CommandError> {
    let url = validate_url(&args.url)?;
    let dest_dir = args
        .dest_dir
        .as_deref()
        .map(validate_display_path)
        .transpose()?;
    let request = EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers: std::collections::BTreeMap::new(),
        dest_dir,
        filename: None,
        priority_mode: dm_protocol::v1::PriorityMode::default(),
        expected_checksum: None,
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused: args.start_paused.unwrap_or(false),
        tags: Vec::new(),
        notes: None,
    };
    let response = with_client(sup, |c| async move { c.enqueue(&request).await }).await?;
    Ok(AddUrlResult {
        id: response.id,
        state: response.state,
        duplicate_of: response.dedup_warning.map(|w| w.existing_id),
    })
}

pub async fn pause_impl(sup: &Supervisor, args: IdArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.pause(&id).await }).await
}

pub async fn resume_impl(sup: &Supervisor, args: ResumeArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let req = ResumeRequest {
        restart_from_zero: args.restart_from_zero.unwrap_or(false),
    };
    with_client(sup, |c| async move { c.resume(&id, req).await }).await
}

pub async fn pause_all_impl(sup: &Supervisor) -> Result<BulkResult, CommandError> {
    with_client(sup, |c| async move { c.pause_all().await })
        .await
        .map(|affected| BulkResult { affected })
}

pub async fn resume_all_impl(sup: &Supervisor) -> Result<BulkResult, CommandError> {
    with_client(sup, |c| async move { c.resume_all(false).await })
        .await
        .map(|affected| BulkResult { affected })
}

// ---------------------------------------------------------------------------------------------
// Tauri command wrappers (names must match `APP_COMMANDS` in build.rs and capabilities/default.json)
// ---------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn get_health(state: State<'_, AppState>) -> Result<HealthView, CommandError> {
    health_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn get_stats(state: State<'_, AppState>) -> Result<StatsView, CommandError> {
    stats_impl(&state.supervisor).await
}

#[tauri::command]
pub fn get_connection_state(state: State<'_, AppState>) -> ConnectionState {
    state.supervisor.state()
}

#[tauri::command]
pub async fn retry_daemon(state: State<'_, AppState>) -> Result<ConnectionState, CommandError> {
    let conn = state.supervisor.connect().await;
    if let Ok(guard) = state.bridge.lock()
        && let Some(bridge) = guard.as_ref()
    {
        bridge.request_resync();
    }
    Ok(conn)
}

#[tauri::command]
pub async fn list_downloads(
    state: State<'_, AppState>,
    args: Option<ListDownloadsArgs>,
) -> Result<DownloadListView, CommandError> {
    list_downloads_impl(&state.supervisor, args.unwrap_or_default()).await
}

#[tauri::command]
pub async fn search_history(
    state: State<'_, AppState>,
    args: SearchHistoryArgs,
) -> Result<SearchHistoryView, CommandError> {
    search_history_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn add_url(
    state: State<'_, AppState>,
    args: AddUrlArgs,
) -> Result<AddUrlResult, CommandError> {
    add_url_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn pause_download(state: State<'_, AppState>, args: IdArgs) -> Result<(), CommandError> {
    pause_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn resume_download(
    state: State<'_, AppState>,
    args: ResumeArgs,
) -> Result<(), CommandError> {
    resume_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn cancel_download(
    state: State<'_, AppState>,
    args: CancelArgs,
) -> Result<(), CommandError> {
    cancel_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn delete_download(state: State<'_, AppState>, args: IdArgs) -> Result<(), CommandError> {
    delete_impl(&state.supervisor, args).await
}

#[tauri::command]
pub fn get_ui_preferences(state: State<'_, AppState>) -> UiPreferencesView {
    state.ui.preferences()
}

#[tauri::command]
pub fn update_ui_preferences<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    patch: UiPreferencesPatch,
) -> Result<UiPreferencesView, CommandError> {
    let silent_changed = patch.silent_mode;
    let updated = state
        .ui
        .apply_preferences_patch(patch)
        .map_err(|_| CommandError::Internal {
            message: "UI preferences could not be saved.".to_owned(),
        })?;
    if let Some(silent) = silent_changed {
        crate::tray::set_silent_checked(&app, silent);
    }
    Ok(updated)
}

#[tauri::command]
pub async fn pause_all(state: State<'_, AppState>) -> Result<BulkResult, CommandError> {
    pause_all_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn resume_all(state: State<'_, AppState>) -> Result<BulkResult, CommandError> {
    resume_all_impl(&state.supervisor).await
}

/// Opens the native folder picker **from Rust** (`tauri-plugin-dialog` is never exposed to JS) and
/// returns a display string only. The daemon validates the path when a download is enqueued.
#[tauri::command]
pub async fn pick_directory<R: Runtime>(
    app: AppHandle<R>,
) -> Result<PickDirectoryResult, CommandError> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_folder())
            .await
            .map_err(|_| CommandError::Internal {
                message: "The folder picker could not be opened.".to_owned(),
            })?;
    let path = picked
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned());
    Ok(PickDirectoryResult { path })
}

#[tauri::command]
pub fn get_portable_status(state: State<'_, AppState>) -> PortableStatus {
    portable_status(
        &state.portable,
        &state.supervisor.state(),
        cfg!(target_os = "macos"),
    )
}

/// Returns (and clears) URLs forwarded from argv by a second launch or the first launch.
#[tauri::command]
pub fn take_pending_urls(state: State<'_, AppState>) -> Vec<String> {
    state
        .pending_urls
        .lock()
        .map(|mut urls| std::mem::take(&mut *urls))
        .unwrap_or_default()
}

/// Explicit quit that leaves the daemon running.
#[tauri::command]
pub fn quit_app<R: Runtime>(app: AppHandle<R>) {
    crate::lifecycle::quit(&app, false);
}

/// Explicit quit that also stops the daemon (`POST /v1/daemon/shutdown`).
#[tauri::command]
pub fn quit_and_stop_daemon<R: Runtime>(app: AppHandle<R>) {
    crate::lifecycle::quit(&app, true);
}

/// Shared by the tray and the quit commands: pause/resume-all with a UI-agnostic result.
pub async fn bulk_from_tray<R: Runtime>(app: &AppHandle<R>, pause: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let _ = if pause {
        pause_all_impl(&state.supervisor).await
    } else {
        resume_all_impl(&state.supervisor).await
    };
}
