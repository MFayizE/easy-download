//! Single-owner Rust WebSocket event bridge (`/v1/events` -> WebView events).
//!
//! * Owns **one** `/v1/events` WebSocket connection per desktop process (via `dm-ipc`).
//! * Coalesces `ProgressBatch` frames per download ID (latest wins) and flushes at most `10 Hz`
//!   (`100 ms`) as `"progress"`, splitting batches so each emitted JSON payload stays `<= 64 KiB`.
//! * Forwards discrete events (`StateChanged`, `Completed`, `DownloadFailed`,
//!   `SmartRefreshRequired`, `MediaPreviewReady`, `RuleApplied`) immediately as `"download-event"`.
//! * On `Lagged { missed }` or WebSocket reconnect: discards pending coalesced progress, performs
//!   **one** windowed resync (`GET /v1/downloads` + `GET /v1/stats`), and emits `"resync"`.
//! * Reconnects with exponential backoff `250 ms -> 5 s`; marks the supervisor `Disconnected`
//!   immediately on drop (well within the `2 s` requirement).
//! * Drops subscription interval to `1000 ms` when the main window is destroyed to tray and
//!   restores `100 ms` + full resync when the window is recreated. The progress window alone gets
//!   `250 ms`.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dm_ipc::{EventStream, IpcClient, IpcError};
use dm_protocol::v1::{
    DownloadEvent, DownloadProgressItem, DownloadState, DownloadStatsResponse, ListFilter,
    ProgressBatch, SegmentProgress,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::{Notify, watch};

use crate::commands::{DownloadRow, StatsView};
use crate::daemon::{Supervisor, follow_updates, public_reason};
use crate::notifications::{NotifyKind, send_os_notification};
use crate::state::AppState;

/// Active-window WebSocket progress subscription interval (`100 ms` = `10 Hz`).
pub const ACTIVE_INTERVAL_MS: u64 = 100;
/// Interval while only the progress window is open: smooth enough, and the user works elsewhere.
pub const PROGRESS_INTERVAL_MS: u64 = 250;
/// Tray-destroyed WebSocket progress subscription interval (`1000 ms` = `1 Hz`).
pub const TRAY_INTERVAL_MS: u64 = 1_000;
/// Hard cap on each emitted `"progress"` JSON payload (`64 KiB`).
pub const MAX_PROGRESS_PAYLOAD_BYTES: usize = 64 * 1024;
/// Initial WS reconnect backoff (`250 ms`).
pub const INITIAL_BACKOFF: Duration = Duration::from_millis(250);
/// Maximum WS reconnect backoff (`5 s`).
pub const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// Windowed resync page size.
pub const RESYNC_PAGE_LIMIT: u32 = 500;

/// Camel-case progress batch emitted to the WebView as `"progress"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressPayload {
    pub seq: u64,
    pub ts_ms: i64,
    pub global_bps: u64,
    pub items: Vec<ProgressItemView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressItemView {
    pub id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub active_workers: u8,
    pub protocol: String,
}

/// Live segment progress snapshot for a download that a window inspects (`"segments"` event).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentProgressView {
    pub id: u32,
    pub start: u64,
    pub end: u64,
    pub cursor: u64,
    pub bps: u64,
}

impl From<SegmentProgress> for SegmentProgressView {
    fn from(s: SegmentProgress) -> Self {
        Self {
            id: s.id,
            start: s.start,
            end: s.end,
            cursor: s.cursor,
            bps: s.bps,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectedSegmentsPayload {
    pub id: String,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub protocol: String,
    pub segments: Vec<SegmentProgressView>,
}

impl From<DownloadProgressItem> for ProgressItemView {
    fn from(item: DownloadProgressItem) -> Self {
        Self {
            id: item.id,
            downloaded_bytes: item.downloaded_bytes,
            total_bytes: item.total_bytes,
            speed_bps: item.speed_bps,
            eta_secs: item.eta_secs,
            active_workers: item.active_workers,
            protocol: format!("{:?}", item.protocol).to_ascii_lowercase(),
        }
    }
}

/// Immediate discrete daemon event emitted to the WebView as `"download-event"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DiscreteEventView {
    StateChanged {
        id: String,
        from: DownloadState,
        to: DownloadState,
        ts_ms: i64,
    },
    SmartRefreshRequired {
        download_id: String,
        original_url: String,
        filename: String,
    },
    MediaPreviewReady {
        id: String,
    },
    Completed {
        id: String,
        total_bytes: u64,
        blake3_hex: String,
    },
    DownloadFailed {
        id: String,
        code: String,
        message: String,
        retryable: bool,
    },
    RuleApplied {
        id: String,
        rule_id: Option<String>,
        rule_name: Option<String>,
        category: String,
    },
    QueueDrainedPowerAction {
        action: String,
        countdown_secs: u64,
    },
    ActionsChanged {
        id: String,
        status: String,
        message: Option<String>,
    },
    /// Another window has deleted it. The daemon has no event for this.
    Removed {
        id: String,
    },
}

/// Single windowed resync payload emitted to the WebView as `"resync"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResyncPayload {
    pub items: Vec<DownloadRow>,
    pub next_cursor: Option<String>,
    pub stats: StatsView,
}

/// Coalesces incoming `ProgressBatch` frames per download ID (latest wins).
#[derive(Debug, Default)]
pub struct ProgressCoalescer {
    seq: u64,
    ts_ms: i64,
    global_bps: u64,
    by_id: BTreeMap<String, ProgressItemView>,
    inspected_segments: BTreeMap<String, InspectedSegmentsPayload>,
}

impl ProgressCoalescer {
    pub fn push(&mut self, batch: ProgressBatch) {
        self.push_with_inspected(batch, &[]);
    }

    pub fn push_with_inspected(&mut self, batch: ProgressBatch, inspected: &[String]) {
        self.seq = batch.seq;
        self.ts_ms = batch.ts_ms;
        self.global_bps = batch.global_bps;
        for item in batch.items {
            if inspected.contains(&item.id) && !item.segments.is_empty() {
                let mut segs: Vec<SegmentProgressView> = item
                    .segments
                    .iter()
                    .cloned()
                    .map(SegmentProgressView::from)
                    .collect();
                // Keep emitted segment payload strictly <= 64 KiB.
                let mut payload = InspectedSegmentsPayload {
                    id: item.id.clone(),
                    total_bytes: item.total_bytes,
                    speed_bps: item.speed_bps,
                    protocol: format!("{:?}", item.protocol).to_ascii_lowercase(),
                    segments: segs,
                };
                while payload.segments.len() > 1
                    && serde_json::to_vec(&payload).map_or(0, |b| b.len())
                        > MAX_PROGRESS_PAYLOAD_BYTES
                {
                    segs = std::mem::take(&mut payload.segments);
                    let half = segs.len() / 2;
                    segs.truncate(half.max(1));
                    payload.segments = segs;
                }
                self.inspected_segments.insert(item.id.clone(), payload);
            }
            self.by_id
                .insert(item.id.clone(), ProgressItemView::from(item));
        }
    }

    pub fn take_inspected_segments(&mut self) -> Vec<InspectedSegmentsPayload> {
        std::mem::take(&mut self.inspected_segments)
            .into_values()
            .collect()
    }

    pub fn clear(&mut self) {
        self.by_id.clear();
        self.inspected_segments.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Drains coalesced items and splits them into payloads guaranteed `<= max_bytes` JSON each
    /// (unless a single item alone exceeds `max_bytes`, in which case it is emitted alone).
    pub fn drain_chunked(&mut self, max_bytes: usize) -> Vec<ProgressPayload> {
        if self.by_id.is_empty() {
            return Vec::new();
        }
        let all_items: Vec<ProgressItemView> =
            std::mem::take(&mut self.by_id).into_values().collect();
        let mut chunks = Vec::new();
        let mut current: Vec<ProgressItemView> = Vec::new();

        for item in all_items {
            current.push(item);
            let candidate = ProgressPayload {
                seq: self.seq,
                ts_ms: self.ts_ms,
                global_bps: self.global_bps,
                items: current.clone(),
            };
            let size = serde_json::to_vec(&candidate).map_or(0, |b| b.len());
            if size > max_bytes && current.len() > 1 {
                let overflow = current.pop();
                chunks.push(ProgressPayload {
                    seq: self.seq,
                    ts_ms: self.ts_ms,
                    global_bps: self.global_bps,
                    items: std::mem::take(&mut current),
                });
                if let Some(last) = overflow {
                    current.push(last);
                }
            }
        }
        if !current.is_empty() {
            chunks.push(ProgressPayload {
                seq: self.seq,
                ts_ms: self.ts_ms,
                global_bps: self.global_bps,
                items: current,
            });
        }
        chunks
    }
}

/// Converts a daemon `DownloadEvent` into a sanitized WebView discrete event (no local paths).
#[must_use]
pub fn to_discrete_view(evt: DownloadEvent) -> Option<DiscreteEventView> {
    match evt {
        DownloadEvent::StateChanged {
            id,
            from,
            to,
            ts_ms,
        } => Some(DiscreteEventView::StateChanged {
            id,
            from,
            to,
            ts_ms,
        }),
        DownloadEvent::SmartRefreshRequired {
            download_id,
            original_url,
            filename,
            ..
        } => Some(DiscreteEventView::SmartRefreshRequired {
            download_id,
            original_url,
            filename,
        }),
        DownloadEvent::MediaPreviewReady { id, .. } => {
            Some(DiscreteEventView::MediaPreviewReady { id })
        }
        DownloadEvent::Completed {
            id,
            total_bytes,
            blake3_hex,
            ..
        } => Some(DiscreteEventView::Completed {
            id,
            total_bytes,
            blake3_hex,
        }),
        DownloadEvent::DownloadFailed {
            id,
            code,
            message,
            retryable,
        } => Some(DiscreteEventView::DownloadFailed {
            id,
            code: crate::commands::code_name(code),
            message: message.chars().take(512).collect(),
            retryable,
        }),
        DownloadEvent::RuleApplied {
            id,
            rule_id,
            rule_name,
            category,
            ..
        } => Some(DiscreteEventView::RuleApplied {
            id,
            rule_id,
            rule_name,
            category,
        }),
        DownloadEvent::QueueDrainedPowerAction {
            action,
            countdown_secs,
        } => Some(DiscreteEventView::QueueDrainedPowerAction {
            action: format!("{action:?}").to_ascii_lowercase(),
            countdown_secs,
        }),
        DownloadEvent::ActionsChanged {
            id,
            status,
            message,
        } => Some(DiscreteEventView::ActionsChanged {
            id,
            status,
            message: message.map(|text| text.chars().take(512).collect()),
        }),
        DownloadEvent::ProgressBatch(_) | DownloadEvent::Lagged { .. } => None,
    }
}

/// Computes bounded exponential backoff (`250 ms -> 500 -> 1000 -> 2000 -> 4000 -> 5000 ms`).
#[must_use]
pub fn next_backoff(current: Duration) -> Duration {
    current.saturating_mul(2).min(MAX_BACKOFF)
}

/// Abstract output sink for unit-testing the bridge without a Tauri window.
pub trait BridgeSink: Send + Sync + 'static {
    fn emit_progress(&self, payload: &ProgressPayload);
    fn emit_segments(&self, _payload: &InspectedSegmentsPayload) {}
    fn emit_discrete(&self, event: &DiscreteEventView);
    fn emit_resync(&self, payload: &ResyncPayload);
    fn on_disconnected(&self, reason: String);
    fn inspected_ids(&self) -> Vec<String> {
        Vec::new()
    }
    fn tick_notifications(&self) {}
}

/// Abstract event/resync source for unit-testing the bridge loop deterministically.
pub trait BridgeSource: Send + Sync + 'static {
    type Stream: EventReader + Send;
    fn subscribe(
        &self,
        interval_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Self::Stream, IpcError>> + Send + '_>>;
    fn fetch_resync(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ResyncPayload, IpcError>> + Send + '_>>;
}

pub trait EventReader {
    fn next_evt(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = Result<Option<DownloadEvent>, IpcError>> + Send + '_>>;
}

impl EventReader for EventStream {
    fn next_evt(
        &mut self,
    ) -> Pin<Box<dyn Future<Output = Result<Option<DownloadEvent>, IpcError>> + Send + '_>> {
        Box::pin(self.next_event())
    }
}

struct IpcBridgeSource {
    supervisor: Arc<Supervisor>,
}

impl BridgeSource for IpcBridgeSource {
    type Stream = EventStream;

    fn subscribe(
        &self,
        interval_ms: u64,
    ) -> Pin<Box<dyn Future<Output = Result<Self::Stream, IpcError>> + Send + '_>> {
        Box::pin(async move {
            let client: IpcClient = if let Some(c) = self.supervisor.client() {
                c
            } else {
                let state = self.supervisor.connect().await;
                if !matches!(state, crate::daemon::ConnectionState::Connected { .. }) {
                    return Err(IpcError::DaemonUnavailable(
                        "daemon not connected".to_owned(),
                    ));
                }
                self.supervisor
                    .client()
                    .ok_or_else(|| IpcError::DaemonUnavailable("daemon not connected".to_owned()))?
            };
            client.subscribe_events(Some(interval_ms)).await
        })
    }

    fn fetch_resync(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<ResyncPayload, IpcError>> + Send + '_>> {
        Box::pin(async move {
            let client = self
                .supervisor
                .client()
                .ok_or_else(|| IpcError::DaemonUnavailable("daemon not connected".to_owned()))?;
            let page = client
                .list_downloads(&ListFilter::default(), Some(RESYNC_PAGE_LIMIT), None)
                .await?;
            let stats: DownloadStatsResponse = client.stats().await?;
            Ok(ResyncPayload {
                items: page.items.into_iter().map(DownloadRow::from).collect(),
                next_cursor: page.next_cursor,
                stats: StatsView::from(stats),
            })
        })
    }
}

struct TauriBridgeSink<R: Runtime> {
    app: AppHandle<R>,
    supervisor: Arc<Supervisor>,
}

/// Resolves a human-readable filename for silent-mode completion notifications without ever
/// falling back to a bare UUID prefix when a real name is available in cache/basket/daemon.
#[must_use]
pub fn resolve_notification_filename(
    cached: Option<String>,
    basket_label: Option<String>,
    fallback_id: &str,
) -> String {
    cached
        .filter(|s| !s.is_empty())
        .or_else(|| basket_label.filter(|s| !s.is_empty()))
        .unwrap_or_else(|| {
            format!(
                "download {}",
                fallback_id.chars().take(8).collect::<String>()
            )
        })
}

fn record_notification<R: Runtime>(app: &AppHandle<R>, kind: NotifyKind) {
    let message = app.try_state::<AppState>().and_then(|state| {
        let mut coalescer = state.notifications.lock().ok()?;
        coalescer.record(kind, std::time::Instant::now())
    });
    if let Some(message) = message {
        send_os_notification(app, &message);
    }
}

impl<R: Runtime> TauriBridgeSink<R> {
    /// Notifies with the name of the download, which is asked from the daemon when it is new here.
    fn notify_about(
        &self,
        id: &str,
        label: Option<String>,
        kind: impl FnOnce(String) -> NotifyKind + Send + 'static,
    ) {
        let cached = self
            .app
            .try_state::<AppState>()
            .and_then(|state| state.lookup_filename(id));
        let client = match (&cached, &label) {
            (None, None) => self.supervisor.client(),
            _ => None,
        };
        let Some(client) = client else {
            let filename = resolve_notification_filename(cached, label, id);
            record_notification(&self.app, kind(filename));
            return;
        };
        let (app, id) = (self.app.clone(), id.to_owned());
        tauri::async_runtime::spawn(async move {
            let fetched = client
                .get_download(&id)
                .await
                .ok()
                .map(|detail| detail.summary.filename);
            if let (Some(name), Some(state)) = (&fetched, app.try_state::<AppState>()) {
                state.remember_filename(&id, name);
            }
            let filename = resolve_notification_filename(fetched, None, &id);
            record_notification(&app, kind(filename));
        });
    }
}

impl<R: Runtime> BridgeSink for TauriBridgeSink<R> {
    fn emit_progress(&self, payload: &ProgressPayload) {
        let _ = self.app.emit("progress", payload);
    }

    fn emit_segments(&self, payload: &InspectedSegmentsPayload) {
        let _ = self.app.emit("segments", payload);
    }

    #[allow(clippy::too_many_lines)]
    fn emit_discrete(&self, event: &DiscreteEventView) {
        if let DiscreteEventView::QueueDrainedPowerAction {
            action,
            countdown_secs,
        } = event
            && action != "none"
        {
            // Arm the one-shot power action guard ONLY from a real daemon QueueDrainedPowerAction event.
            let armed_dto = match action.as_str() {
                "sleep" => Some(dm_protocol::v1::SessionPowerActionDto::Sleep),
                "shutdown" => Some(dm_protocol::v1::SessionPowerActionDto::Shutdown),
                _ => None,
            };
            if let Some(dto) = armed_dto
                && let Some(state) = self.app.try_state::<AppState>()
                && let Ok(mut g) = state.armed_power_countdown.lock()
            {
                *g = Some(dto);
            }
            // Restore/focus main window so the user ALWAYS sees the 60 s Cancel button.
            if let Ok(win) = crate::window::create_main_window(&self.app) {
                let _ = win.show();
                let _ = win.set_focus();
            }
            let _ = self.app.emit(
                "power-countdown",
                serde_json::json!({ "action": action, "countdownSecs": countdown_secs }),
            );
            return;
        }
        let _ = self.app.emit("download-event", event);
        if let Some(state) = self.app.try_state::<AppState>() {
            // Keep Drop Basket recent-item state badges live.
            let state_update = match event {
                DiscreteEventView::StateChanged { id, to, .. } => Some((id.as_str(), *to)),
                DiscreteEventView::Completed { id, .. } => {
                    Some((id.as_str(), DownloadState::Completed))
                }
                DiscreteEventView::DownloadFailed { id, .. } => {
                    Some((id.as_str(), DownloadState::Failed))
                }
                DiscreteEventView::SmartRefreshRequired { download_id, .. } => {
                    Some((download_id.as_str(), DownloadState::AwaitingRefresh))
                }
                _ => None,
            };
            // From running to running: it only goes on in another folder.
            let moved =
                matches!(event, DiscreteEventView::StateChanged { from, to, .. } if from == to);
            if let Some((id, to)) = state_update.filter(|_| !moved) {
                crate::arrival::on_state(&self.app, id, to);
            }
            let mut basket_label: Option<String> = None;
            if let Some((target_id, new_state)) = state_update
                && let Ok(mut list) = state.basket_recent.lock()
                && let Some(item) = list.iter_mut().find(|x| x.id == target_id)
            {
                item.state = new_state;
                basket_label = Some(item.label.clone());
            }

            if let DiscreteEventView::SmartRefreshRequired {
                download_id,
                filename,
                ..
            } = event
            {
                state.remember_filename(download_id, filename);
            }

            // The window shows its own messages while the user works in it. In every other case,
            // and always in silent mode, Windows says it. No window is raised or focused.
            if !state.ui.silent_mode() && crate::window::user_works_in_main_window(&state) {
                return;
            }
            // The progress window says it, too, while the user looks at it.
            if state_update.is_some_and(|(id, _)| state.progress_window.holds(id))
                && crate::window::user_looks_at_progress(&self.app, &state)
            {
                return;
            }
            match event {
                DiscreteEventView::Completed { id, .. } => {
                    self.notify_about(id, basket_label, |filename| NotifyKind::Completed {
                        filename,
                    });
                }
                DiscreteEventView::DownloadFailed { id, message, .. } => {
                    let reason = crate::notifications::short_reason(message).to_owned();
                    self.notify_about(id, basket_label, |filename| NotifyKind::Failed {
                        filename,
                        reason,
                    });
                }
                DiscreteEventView::SmartRefreshRequired { filename, .. } => {
                    let filename = filename.clone();
                    record_notification(&self.app, NotifyKind::RefreshRequired { filename });
                }
                DiscreteEventView::ActionsChanged { id, status, .. }
                    if status == "needs_password" =>
                {
                    self.notify_about(id, basket_label, |filename| NotifyKind::PasswordRequired {
                        filename,
                    });
                }
                _ => {}
            }
        }
    }

    fn emit_resync(&self, payload: &ResyncPayload) {
        if let Some(state) = self.app.try_state::<AppState>() {
            for row in &payload.items {
                state.remember_filename(&row.id, &row.filename);
            }
        }
        crate::arrival::on_resync(&self.app, &payload.items);
        let _ = self.app.emit("resync", payload);
    }

    fn on_disconnected(&self, reason: String) {
        self.supervisor.mark_disconnected(reason);
    }

    fn inspected_ids(&self) -> Vec<String> {
        self.app
            .try_state::<AppState>()
            .map(|state| state.inspected_ids())
            .unwrap_or_default()
    }

    fn tick_notifications(&self) {
        if let Some(state) = self.app.try_state::<AppState>() {
            let due = state
                .notifications
                .lock()
                .ok()
                .and_then(|mut c| c.flush_if_due(std::time::Instant::now()));
            if let Some(m) = due {
                send_os_notification(&self.app, &m);
            }
        }
    }
}

/// Handle controlling the single background WebSocket bridge task.
pub struct EventBridge {
    interval_tx: watch::Sender<u64>,
    resync_notify: Arc<Notify>,
    main_visible: AtomicBool,
    progress_visible: AtomicBool,
}

impl EventBridge {
    /// Spawns the production bridge backed by [`Supervisor`] and Tauri `app.emit(...)`.
    pub fn start<R: Runtime>(app: AppHandle<R>, supervisor: Arc<Supervisor>) -> Self {
        let (interval_tx, interval_rx) = watch::channel(ACTIVE_INTERVAL_MS);
        let resync_notify = Arc::new(Notify::new());
        let source = Arc::new(IpcBridgeSource {
            supervisor: Arc::clone(&supervisor),
        });
        tauri::async_runtime::spawn(follow_updates(Arc::clone(&supervisor)));
        let sink = Arc::new(TauriBridgeSink { app, supervisor });
        let notify_bg = Arc::clone(&resync_notify);
        tauri::async_runtime::spawn(async move {
            run_bridge_loop(
                source,
                sink,
                interval_rx,
                notify_bg,
                Duration::from_millis(ACTIVE_INTERVAL_MS),
            )
            .await;
        });
        Self {
            interval_tx,
            resync_notify,
            main_visible: AtomicBool::new(true),
            progress_visible: AtomicBool::new(false),
        }
    }

    /// Adjusts subscription rate when the main window is destroyed to tray (`1000 ms`) or restored
    /// (`100 ms` + immediate single resync).
    pub fn set_main_visible(&self, visible: bool) {
        self.main_visible.store(visible, Ordering::SeqCst);
        self.adjust_interval();
        if visible {
            self.resync_notify.notify_one();
        }
    }

    pub fn set_progress_visible(&self, visible: bool) {
        self.progress_visible.store(visible, Ordering::SeqCst);
        self.adjust_interval();
    }

    fn adjust_interval(&self) {
        let target = interval_for(
            self.main_visible.load(Ordering::SeqCst),
            self.progress_visible.load(Ordering::SeqCst),
        );
        // Another interval means another connection.
        self.interval_tx
            .send_if_modified(|now| std::mem::replace(now, target) != target);
    }

    /// Requests an immediate single resync (e.g., after manual Retry).
    pub fn request_resync(&self) {
        self.resync_notify.notify_one();
    }
}

/// How often the windows that the user can see need the progress.
#[must_use]
pub const fn interval_for(main_visible: bool, progress_visible: bool) -> u64 {
    match (main_visible, progress_visible) {
        (true, _) => ACTIVE_INTERVAL_MS,
        (false, true) => PROGRESS_INTERVAL_MS,
        (false, false) => TRAY_INTERVAL_MS,
    }
}

/// Core reconnect/coalescing/resync loop (testable without a Tauri runtime).
#[allow(clippy::too_many_lines)]
pub async fn run_bridge_loop<S, K>(
    source: Arc<S>,
    sink: Arc<K>,
    mut interval_rx: watch::Receiver<u64>,
    resync_notify: Arc<Notify>,
    flush_every: Duration,
) where
    S: BridgeSource,
    K: BridgeSink,
{
    let mut backoff = INITIAL_BACKOFF;
    let mut coalescer = ProgressCoalescer::default();

    loop {
        let interval_ms = *interval_rx.borrow_and_update();
        let mut stream = match source.subscribe(interval_ms).await {
            Ok(s) => {
                backoff = INITIAL_BACKOFF;
                // On every (re)connect, discard stale progress and perform one windowed resync.
                coalescer.clear();
                if let Ok(payload) = source.fetch_resync().await {
                    sink.emit_resync(&payload);
                }
                s
            }
            Err(err) => {
                sink.on_disconnected(public_reason(&err));
                tokio::select! {
                    () = tokio::time::sleep(backoff) => {}
                    () = resync_notify.notified() => {
                        backoff = INITIAL_BACKOFF;
                    }
                    changed = interval_rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
                backoff = next_backoff(backoff);
                continue;
            }
        };

        let mut flush_tick = tokio::time::interval(flush_every);
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        flush_tick.tick().await;

        let mut disconnected_reason: Option<String> = None;
        loop {
            tokio::select! {
                changed = interval_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    // Re-open WS with updated `interval_ms` (100 ms <-> 1000 ms).
                    break;
                }
                () = resync_notify.notified() => {
                    coalescer.clear();
                    if let Ok(payload) = source.fetch_resync().await {
                        sink.emit_resync(&payload);
                    }
                }
                _ = flush_tick.tick() => {
                    for chunk in coalescer.drain_chunked(MAX_PROGRESS_PAYLOAD_BYTES) {
                        sink.emit_progress(&chunk);
                    }
                    for seg_payload in coalescer.take_inspected_segments() {
                        sink.emit_segments(&seg_payload);
                    }
                    sink.tick_notifications();
                }
                res = stream.next_evt() => {
                    match res {
                        Ok(Some(DownloadEvent::ProgressBatch(batch))) => {
                            coalescer.push_with_inspected(batch, &sink.inspected_ids());
                        }
                        Ok(Some(DownloadEvent::Lagged { .. })) => {
                            coalescer.clear();
                            if let Ok(payload) = source.fetch_resync().await {
                                sink.emit_resync(&payload);
                            }
                        }
                        Ok(Some(other)) => {
                            if let Some(view) = to_discrete_view(other) {
                                sink.emit_discrete(&view);
                            }
                        }
                        Ok(None) => {
                            disconnected_reason = Some("The download daemon closed the event stream.".to_owned());
                            break;
                        }
                        Err(err) => {
                            disconnected_reason = Some(public_reason(&err));
                            break;
                        }
                    }
                }
            }
        }

        if let Some(reason) = disconnected_reason {
            coalescer.clear();
            sink.on_disconnected(reason);
            tokio::select! {
                () = tokio::time::sleep(backoff) => {}
                () = resync_notify.notified() => {
                    backoff = INITIAL_BACKOFF;
                }
                changed = interval_rx.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            backoff = next_backoff(backoff);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use dm_protocol::v1::{DownloadProgressItem, ProtocolKind};
    use tokio::sync::mpsc;

    use super::*;

    fn prog_batch(seq: u64, id: &str, bytes: u64, bps: u64) -> DownloadEvent {
        DownloadEvent::ProgressBatch(ProgressBatch {
            seq,
            ts_ms: 1000 + seq.cast_signed(),
            global_bps: bps,
            items: vec![DownloadProgressItem {
                id: id.to_owned(),
                downloaded_bytes: bytes,
                total_bytes: Some(10_000),
                speed_bps: bps,
                eta_secs: Some(1),
                active_workers: 4,
                protocol: ProtocolKind::H2,
                segments: Vec::new(),
            }],
        })
    }

    #[test]
    fn coalescer_keeps_latest_per_id_and_splits_oversized_payloads() {
        let mut c = ProgressCoalescer::default();
        c.push(ProgressBatch {
            seq: 1,
            ts_ms: 100,
            global_bps: 10,
            items: vec![DownloadProgressItem {
                id: "a".into(),
                downloaded_bytes: 100,
                total_bytes: Some(1000),
                speed_bps: 10,
                eta_secs: Some(90),
                active_workers: 1,
                protocol: ProtocolKind::H1,
                segments: Vec::new(),
            }],
        });
        c.push(ProgressBatch {
            seq: 2,
            ts_ms: 120,
            global_bps: 50,
            items: vec![
                DownloadProgressItem {
                    id: "a".into(),
                    downloaded_bytes: 500,
                    total_bytes: Some(1000),
                    speed_bps: 50,
                    eta_secs: Some(10),
                    active_workers: 2,
                    protocol: ProtocolKind::H2,
                    segments: Vec::new(),
                },
                DownloadProgressItem {
                    id: "b".into(),
                    downloaded_bytes: 20,
                    total_bytes: Some(100),
                    speed_bps: 20,
                    eta_secs: Some(4),
                    active_workers: 1,
                    protocol: ProtocolKind::H3,
                    segments: Vec::new(),
                },
            ],
        });
        let chunks = c.drain_chunked(MAX_PROGRESS_PAYLOAD_BYTES);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].seq, 2);
        assert_eq!(chunks[0].items.len(), 2);
        assert_eq!(chunks[0].items[0].id, "a");
        assert_eq!(chunks[0].items[0].downloaded_bytes, 500);
        assert_eq!(chunks[0].items[1].protocol, "h3");

        // Now force splitting with > 64 KiB of items.
        for i in 0..800u64 {
            c.push(ProgressBatch {
                seq: 10 + i,
                ts_ms: 200,
                global_bps: 100,
                items: vec![DownloadProgressItem {
                    id: format!("0190a3f2-7b1c-7d2e-9a4b-{i:012x}"),
                    downloaded_bytes: i * 1024,
                    total_bytes: Some(1_000_000),
                    speed_bps: 500,
                    eta_secs: Some(12),
                    active_workers: 4,
                    protocol: ProtocolKind::H2,
                    segments: Vec::new(),
                }],
            });
        }
        let split = c.drain_chunked(MAX_PROGRESS_PAYLOAD_BYTES);
        assert!(split.len() >= 2, "must split oversized batch > 64 KiB");
        let total_items: usize = split.iter().map(|s| s.items.len()).sum();
        assert_eq!(total_items, 800);
        for chunk in &split {
            let len = serde_json::to_vec(chunk).unwrap().len();
            assert!(len <= MAX_PROGRESS_PAYLOAD_BYTES, "chunk {len} > 64 KiB");
        }
    }

    #[test]
    fn backoff_progresses_250ms_to_5s_cap() {
        let b1 = next_backoff(INITIAL_BACKOFF);
        let b2 = next_backoff(b1);
        let b3 = next_backoff(b2);
        let b4 = next_backoff(b3);
        let b5 = next_backoff(b4);
        assert_eq!(b1, Duration::from_millis(500));
        assert_eq!(b2, Duration::from_millis(1000));
        assert_eq!(b3, Duration::from_millis(2000));
        assert_eq!(b4, Duration::from_millis(4000));
        assert_eq!(b5, Duration::from_secs(5));
        assert_eq!(next_backoff(b5), Duration::from_secs(5));
    }

    type FakeEventRx = mpsc::Receiver<Result<Option<DownloadEvent>, IpcError>>;

    struct FakeStream(FakeEventRx);
    impl EventReader for FakeStream {
        fn next_evt(
            &mut self,
        ) -> Pin<Box<dyn Future<Output = Result<Option<DownloadEvent>, IpcError>> + Send + '_>>
        {
            Box::pin(async move { self.0.recv().await.unwrap_or(Ok(None)) })
        }
    }

    struct FakeSource {
        streams: Mutex<Vec<FakeEventRx>>,
        resync_calls: AtomicUsize,
        intervals: Mutex<Vec<u64>>,
    }
    impl BridgeSource for FakeSource {
        type Stream = FakeStream;
        fn subscribe(
            &self,
            interval_ms: u64,
        ) -> Pin<Box<dyn Future<Output = Result<Self::Stream, IpcError>> + Send + '_>> {
            self.intervals.lock().unwrap().push(interval_ms);
            let rx = self.streams.lock().unwrap().pop();
            Box::pin(async move {
                match rx {
                    Some(r) => Ok(FakeStream(r)),
                    None => Err(IpcError::DaemonUnavailable("done".into())),
                }
            })
        }
        fn fetch_resync(
            &self,
        ) -> Pin<Box<dyn Future<Output = Result<ResyncPayload, IpcError>> + Send + '_>> {
            self.resync_calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(ResyncPayload {
                    items: Vec::new(),
                    next_cursor: None,
                    stats: StatsView::default(),
                })
            })
        }
    }

    #[derive(Default)]
    struct FakeSink {
        progress: Mutex<Vec<ProgressPayload>>,
        discrete: Mutex<Vec<DiscreteEventView>>,
        resyncs: AtomicUsize,
        disconnects: AtomicUsize,
    }
    impl BridgeSink for FakeSink {
        fn emit_progress(&self, payload: &ProgressPayload) {
            self.progress.lock().unwrap().push(payload.clone());
        }
        fn emit_discrete(&self, event: &DiscreteEventView) {
            self.discrete.lock().unwrap().push(event.clone());
        }
        fn emit_resync(&self, _payload: &ResyncPayload) {
            self.resyncs.fetch_add(1, Ordering::SeqCst);
        }
        fn on_disconnected(&self, _reason: String) {
            self.disconnects.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn bridge_coalesces_handles_lagged_with_single_resync_and_reports_disconnect() {
        let (tx1, rx1) = mpsc::channel(16);
        let source = Arc::new(FakeSource {
            streams: Mutex::new(vec![rx1]),
            resync_calls: AtomicUsize::new(0),
            intervals: Mutex::new(Vec::new()),
        });
        let sink = Arc::new(FakeSink::default());
        let (_itx, irx) = watch::channel(ACTIVE_INTERVAL_MS);
        let notify = Arc::new(Notify::new());

        let task = tokio::spawn(run_bridge_loop(
            Arc::clone(&source),
            Arc::clone(&sink),
            irx,
            Arc::clone(&notify),
            Duration::from_millis(80),
        ));

        // 1. Send burst of progress frames + 1 discrete event -> coalesced & immediate.
        tx1.send(Ok(Some(prog_batch(1, "dl-1", 100, 50))))
            .await
            .unwrap();
        tx1.send(Ok(Some(prog_batch(2, "dl-1", 300, 90))))
            .await
            .unwrap();
        tx1.send(Ok(Some(DownloadEvent::RuleApplied {
            id: "dl-1".into(),
            rule_id: Some("r1".into()),
            rule_name: Some("ISOs".into()),
            category: "ISOs".into(),
            dest_dir: "/secret/path".into(),
        })))
        .await
        .unwrap();

        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(sink.discrete.lock().unwrap().len(), 1);
        let prog = sink.progress.lock().unwrap().clone();
        assert_eq!(prog.len(), 1);
        assert_eq!(prog[0].items[0].downloaded_bytes, 300);

        // 2. Send stale progress followed immediately by Lagged -> stale discarded + 1 resync.
        tx1.send(Ok(Some(prog_batch(3, "dl-1", 400, 95))))
            .await
            .unwrap();
        tx1.send(Ok(Some(DownloadEvent::Lagged { missed: 12 })))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(120)).await;
        // 1 initial resync on connect + 1 on Lagged = 2.
        assert_eq!(sink.resyncs.load(Ordering::SeqCst), 2);
        assert_eq!(
            sink.progress.lock().unwrap().len(),
            1,
            "stale batch discarded on Lagged"
        );

        // 3. Close stream -> Disconnected emitted immediately (< 2 s).
        let drop_at = std::time::Instant::now();
        drop(tx1);
        for _ in 0..40 {
            if sink.disconnects.load(Ordering::SeqCst) >= 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(sink.disconnects.load(Ordering::SeqCst) >= 1);
        assert!(drop_at.elapsed() < Duration::from_secs(2));

        task.abort();
    }

    #[test]
    fn coalescer_emits_segments_only_for_inspected_id_and_caps_payload_at_64kib() {
        let mut c = ProgressCoalescer::default();
        let make_seg = |i: u32| SegmentProgress {
            id: i,
            start: u64::from(i) * 1_048_576,
            end: u64::from(i + 1) * 1_048_576,
            cursor: u64::from(i) * 1_048_576 + 512,
            bps: 10_000,
        };
        let batch = ProgressBatch {
            seq: 1,
            ts_ms: 100,
            global_bps: 10_000,
            items: vec![
                DownloadProgressItem {
                    id: "other".into(),
                    downloaded_bytes: 100,
                    total_bytes: Some(1_000_000),
                    speed_bps: 5_000,
                    eta_secs: Some(10),
                    active_workers: 2,
                    protocol: ProtocolKind::H2,
                    segments: vec![make_seg(0)],
                },
                DownloadProgressItem {
                    id: "inspected".into(),
                    downloaded_bytes: 200,
                    total_bytes: Some(2_000_000_000),
                    speed_bps: 5_000,
                    eta_secs: Some(10),
                    active_workers: 8,
                    protocol: ProtocolKind::H3,
                    segments: (0..2_000).map(make_seg).collect(),
                },
            ],
        };

        // Non-matching inspected ID emits nothing.
        c.push_with_inspected(batch.clone(), &["missing".to_owned()]);
        assert_eq!(c.take_inspected_segments().len(), 0);

        // Two windows can each show another download.
        c.push_with_inspected(batch.clone(), &["inspected".to_owned(), "other".to_owned()]);
        assert_eq!(c.take_inspected_segments().len(), 2);

        // Matching inspected ID emits strictly for that ID and caps JSON <= 64 KiB.
        c.push_with_inspected(batch, &["inspected".to_owned()]);
        let mut all = c.take_inspected_segments();
        assert_eq!(all.len(), 1);
        let segs = all.remove(0);
        assert_eq!(segs.id, "inspected");
        assert_eq!(segs.protocol, "h3");
        assert_ne!(segs.segments.len(), 0);
        let json_len = serde_json::to_vec(&segs).unwrap().len();
        assert!(
            json_len <= MAX_PROGRESS_PAYLOAD_BYTES,
            "segment payload {json_len} > 64 KiB"
        );
    }

    #[test]
    fn the_visible_windows_decide_how_often_progress_comes() {
        assert_eq!(interval_for(true, true), ACTIVE_INTERVAL_MS);
        assert_eq!(interval_for(true, false), ACTIVE_INTERVAL_MS);
        assert_eq!(interval_for(false, true), PROGRESS_INTERVAL_MS);
        assert_eq!(interval_for(false, false), TRAY_INTERVAL_MS);
    }

    #[test]
    fn notification_filename_prefers_cached_then_basket_then_labelled_fallback() {
        assert_eq!(
            resolve_notification_filename(
                Some("ubuntu-24.04.iso".into()),
                Some("fallback.iso".into()),
                "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b"
            ),
            "ubuntu-24.04.iso"
        );
        assert_eq!(
            resolve_notification_filename(
                None,
                Some("archive.tar.zst".into()),
                "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b"
            ),
            "archive.tar.zst"
        );
        assert_eq!(
            resolve_notification_filename(None, None, "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b"),
            "download 0190a3f2"
        );
    }
}
