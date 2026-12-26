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
use dm_protocol::Redacted;
use dm_protocol::allowed_hosts::{HostListProblem, normalize_allowed_hosts};
use dm_protocol::curl::parse_curl_command as read_curl_command;
use dm_protocol::request_headers::{HeaderProblem, check_request_headers};
use dm_protocol::v1::{
    AdaptiveThrottleConfig, CancelRequest, ChecksumAlgo, ChecksumSpec, DownloadDetail,
    DownloadState, DownloadStatsResponse, DownloadSummary, EnqueueRequest, FilePresence,
    HealthResponse, Http3Mode, LinePlace, ListFilter, PriorityMode, RefreshRequest,
    RefreshVerificationMethod, RelinkRequest, ResumeRequest, RoutingRuleSpec, RuleTestRequest,
    RuleTestResponse, ScheduleConfig, ScheduleSlot, SearchResponse, SegmentState, SettingsPatch,
    SettingsView, SignatureStatus, ThrottleReason, VerifyRequest,
};
use dm_protocol::v1::{
    DownloadDiagnostics, DownloadQueueSpec, MeteredStatus, PauseReason, TorrentActivity,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

use crate::daemon::{ConnectionState, Supervisor, public_reason};
use crate::progress_window::{self, ArrangeProgressArgs, ProgressOptionsArgs, ProgressWindowView};
use crate::save_prompt::{self, FinishSaveArgs, SavePromptView};
use crate::startup::{self, StartupView};
use crate::state::{AppState, BasketItemView, PortableInfo};
use crate::ui_state::{ThemePref, UiPreferencesPatch, UiPreferencesView};
use crate::validate::{
    ValidationError, validate_display_path, validate_download_id, validate_download_link,
    validate_filename, validate_limit, validate_small_string, validate_url,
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
                code: code_name(*code),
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
pub(crate) async fn with_client<T, F, Fut>(sup: &Supervisor, f: F) -> Result<T, CommandError>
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
    pub effective_max_bps: Option<u64>,
    pub throttle_reason: Option<ThrottleReason>,
    pub metered_status: MeteredStatus,
}

impl From<DownloadStatsResponse> for StatsView {
    fn from(s: DownloadStatsResponse) -> Self {
        Self {
            counts_by_state: s.counts_by_state,
            counts_by_category: s.counts_by_category,
            global_bps: s.global_bps,
            active: s.active,
            queued: s.queued,
            effective_max_bps: s.effective_max_bps,
            throttle_reason: s.throttle_reason,
            metered_status: s.metered_status,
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

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeleteArgs {
    pub id: String,
    /// For good.
    pub delete_file: Option<bool>,
    /// To the recycle bin.
    pub trash: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentViewDto {
    pub segment_id: u32,
    pub start_offset: u64,
    pub end_offset: u64,
    pub verified_cursor: u64,
    pub state: SegmentState,
    pub speed_bps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadDetailView {
    pub summary: DownloadRow,
    pub final_path: Option<String>,
    pub final_url: Option<String>,
    pub referrer_url: Option<String>,
    pub source_title: Option<String>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    pub computed_blake3: Option<String>,
    pub computed_sha256: Option<String>,
    pub expected_checksum_algo: Option<String>,
    pub expected_checksum_hex: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub error_message: Option<String>,
    pub protocol: Option<String>,
    pub motw_mechanism: Option<String>,
    /// Names only: a stored value never reaches the web view.
    pub request_header_names: Vec<String>,
    pub handoff: Option<HandoffDto>,
    /// State of the checks and actions after the download, `null` if there were none.
    pub postproc_status: Option<String>,
    pub postproc_message: Option<String>,
    pub signature: Option<SignatureDto>,
    pub segments: Vec<SegmentViewDto>,
}

/// The saved remote that took a download over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffDto {
    pub remote_label: String,
    pub remote_download_id: String,
    pub handed_off_at: i64,
}

impl From<dm_protocol::v1::HandoffView> for HandoffDto {
    fn from(h: dm_protocol::v1::HandoffView) -> Self {
        Self {
            remote_label: h.remote_label,
            remote_download_id: h.remote_download_id,
            handed_off_at: h.handed_off_at,
        }
    }
}

/// One BitTorrent peer (local IPC only; the daemon never sends addresses over the network).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerView {
    pub addr: String,
    pub bytes_downloaded: u64,
    pub bytes_uploaded: u64,
    pub connected: bool,
    pub evicted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSeedView {
    pub host: String,
    pub bytes_downloaded: u64,
    pub evicted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadPeersView {
    pub id: String,
    pub is_torrent: bool,
    pub peer_count: u32,
    pub peers: Vec<PeerView>,
    pub peers_redacted: bool,
    pub bytes_from_peers: u64,
    pub bytes_from_webseeds: u64,
    pub webseeds: Vec<WebSeedView>,
}

impl From<dm_protocol::v1::DownloadPeersResponse> for DownloadPeersView {
    fn from(p: dm_protocol::v1::DownloadPeersResponse) -> Self {
        Self {
            id: p.id,
            is_torrent: p.is_torrent,
            peer_count: p.peer_count,
            peers: p
                .peers
                .into_iter()
                .map(|x| PeerView {
                    addr: x.addr,
                    bytes_downloaded: x.bytes_downloaded,
                    bytes_uploaded: x.bytes_uploaded,
                    connected: x.connected,
                    evicted: x.evicted,
                })
                .collect(),
            peers_redacted: p.peers_redacted,
            bytes_from_peers: p.bytes_from_peers,
            bytes_from_webseeds: p.bytes_from_webseeds,
            webseeds: p
                .webseeds
                .into_iter()
                .map(|w| WebSeedView {
                    host: w.host,
                    bytes_downloaded: w.bytes_downloaded,
                    evicted: w.evicted,
                })
                .collect(),
        }
    }
}

impl From<DownloadDetail> for DownloadDetailView {
    fn from(d: DownloadDetail) -> Self {
        let final_path = d.summary.final_path.clone();
        let computed_blake3 = d.summary.computed_blake3.clone();
        Self {
            summary: DownloadRow::from(d.summary),
            final_path,
            final_url: d.final_url,
            referrer_url: d.referrer_url,
            source_title: d.source_title,
            accept_ranges: d.accept_ranges,
            etag: d.etag,
            last_modified: d.last_modified,
            content_type: d.content_type,
            computed_blake3,
            computed_sha256: d.computed_sha256,
            expected_checksum_algo: d
                .expected_checksum
                .as_ref()
                .map(|c| format!("{:?}", c.algo).to_ascii_lowercase()),
            expected_checksum_hex: d.expected_checksum.map(|c| c.hex),
            tags: d.tags,
            notes: d.notes,
            error_message: d.error_message,
            protocol: d.protocol.map(|p| format!("{p:?}").to_ascii_lowercase()),
            motw_mechanism: d.motw_mechanism,
            request_header_names: d.request_header_names,
            handoff: d.handoff.map(HandoffDto::from),
            postproc_status: d.postproc_status,
            postproc_message: d.postproc_message,
            signature: d.signature.map(SignatureDto::from),
            segments: d
                .segments
                .into_iter()
                .map(|s| SegmentViewDto {
                    segment_id: s.segment_id,
                    start_offset: s.start_offset,
                    end_offset: s.end_offset,
                    verified_cursor: s.verified_cursor,
                    state: s.state,
                    speed_bps: s.speed_bps,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VerifyArgs {
    pub id: String,
    pub algo: Option<ChecksumAlgo>,
    pub expected_hex: Option<String>,
    #[serde(default)]
    pub check_signature: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyView {
    pub matched: bool,
    pub algo: ChecksumAlgo,
    pub computed_hex: String,
    pub blake3_hex: String,
    /// `null` unless the signature was to be checked.
    pub signature: Option<SignatureDto>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RefreshArgs {
    pub id: String,
    pub new_url: String,
    pub referrer_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshView {
    pub id: String,
    pub verified_by: RefreshVerificationMethod,
    pub state: DownloadState,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RelinkArgs {
    pub id: String,
    pub new_path: String,
    pub verify_blake3: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelinkView {
    pub id: String,
    pub file_presence: FilePresence,
    pub final_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(clippy::struct_excessive_bools)] // independent switches, as the daemon sends them
pub struct SettingsViewDto {
    pub default_dest_dir: String,
    pub max_concurrent_downloads: u8,
    pub default_max_conns_per_download: u8,
    pub write_buffer_mb: u8,
    pub global_max_bps: Option<u64>,
    pub http3_mode: Http3Mode,
    pub overwrite_existing: bool,
    pub sqlite_synchronous_full: bool,
    pub pause_on_metered: bool,
    pub keep_awake: bool,
    pub overflow_dir: Option<String>,
    pub queues: Vec<QueueDto>,
    pub watch_dir: Option<String>,
}

/// A named queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct QueueDto {
    pub id: String,
    pub name: String,
    pub max_concurrent: u8,
    pub max_bps: Option<u64>,
    /// Both or none of the hours are set.
    pub start_hour: Option<u8>,
    pub end_hour: Option<u8>,
    pub enabled: bool,
}

impl From<DownloadQueueSpec> for QueueDto {
    fn from(q: DownloadQueueSpec) -> Self {
        Self {
            id: q.id,
            name: q.name,
            max_concurrent: q.max_concurrent,
            max_bps: q.max_bps,
            start_hour: q.schedule_start_hour,
            end_hour: q.schedule_end_hour,
            enabled: q.enabled,
        }
    }
}

impl From<QueueDto> for DownloadQueueSpec {
    fn from(q: QueueDto) -> Self {
        Self {
            id: q.id,
            name: q.name,
            max_concurrent: q.max_concurrent,
            max_bps: q.max_bps,
            schedule_start_hour: q.start_hour,
            schedule_end_hour: q.end_hour,
            enabled: q.enabled,
        }
    }
}

impl From<SettingsView> for SettingsViewDto {
    fn from(s: SettingsView) -> Self {
        Self {
            default_dest_dir: s.default_dest_dir,
            max_concurrent_downloads: s.max_concurrent_downloads,
            default_max_conns_per_download: s.default_max_conns_per_download,
            write_buffer_mb: s.write_buffer_mb,
            global_max_bps: s.global_max_bps,
            http3_mode: s.http3_mode,
            overwrite_existing: s.overwrite_existing,
            sqlite_synchronous_full: s.sqlite_synchronous_full,
            pause_on_metered: s.pause_on_metered,
            keep_awake: s.keep_awake,
            overflow_dir: s.overflow_dir,
            queues: s.queues.into_iter().map(QueueDto::from).collect(),
            watch_dir: s.watch_dir,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingsPatchDto {
    pub default_dest_dir: Option<String>,
    pub max_concurrent_downloads: Option<u8>,
    pub default_max_conns_per_download: Option<u8>,
    pub write_buffer_mb: Option<u8>,
    /// `null` removes the limit.
    #[serde(default, deserialize_with = "dm_protocol::v1::present")]
    pub global_max_bps: Option<Option<u64>>,
    pub http3_mode: Option<Http3Mode>,
    pub overwrite_existing: Option<bool>,
    pub sqlite_synchronous_full: Option<bool>,
    pub pause_on_metered: Option<bool>,
    pub keep_awake: Option<bool>,
    /// `null` removes the folder.
    #[serde(default, deserialize_with = "dm_protocol::v1::present")]
    pub overflow_dir: Option<Option<String>>,
    /// Replaces all named queues.
    pub queues: Option<Vec<QueueDto>>,
    /// `null` stops watching.
    #[serde(default, deserialize_with = "dm_protocol::v1::present")]
    pub watch_dir: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BasketRecentView {
    pub items: Vec<BasketItemView>,
    pub global_bps: u64,
    pub is_wayland: bool,
    /// The theme chosen in the main window, which this window follows.
    pub theme: ThemePref,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RoutingRuleDto {
    pub id: Option<String>,
    pub priority: i32,
    pub enabled: bool,
    pub name: String,
    pub match_domain_glob: Option<String>,
    pub match_mime_glob: Option<String>,
    pub match_ext_glob: Option<String>,
    pub match_url_regex: Option<String>,
    pub min_size_bytes: Option<u64>,
    pub max_size_bytes: Option<u64>,
    pub target_dir: String,
    pub filename_template: String,
    pub category: String,
    pub priority_mode: PriorityMode,
}

impl From<RoutingRuleSpec> for RoutingRuleDto {
    fn from(r: RoutingRuleSpec) -> Self {
        Self {
            id: r.id,
            priority: r.priority,
            enabled: r.enabled,
            name: r.name,
            match_domain_glob: r.match_domain_glob,
            match_mime_glob: r.match_mime_glob,
            match_ext_glob: r.match_ext_glob,
            match_url_regex: r.match_url_regex,
            min_size_bytes: r.min_size_bytes,
            max_size_bytes: r.max_size_bytes,
            target_dir: r.target_dir,
            filename_template: r.filename_template,
            category: r.category,
            priority_mode: r.priority_mode,
        }
    }
}

impl RoutingRuleDto {
    fn into_spec(self) -> Result<RoutingRuleSpec, CommandError> {
        let name = validate_small_string("name", self.name.trim())?;
        let target_dir = validate_display_path(&self.target_dir)?;
        let filename_template = validate_small_string("filenameTemplate", &self.filename_template)?;
        let category = validate_small_string("category", self.category.trim())?;
        if let Some(ref re) = self.match_url_regex
            && re.len() > 512
        {
            return Err(CommandError::Validation {
                message: "matchUrlRegex exceeds 512 bytes".to_owned(),
            });
        }
        Ok(RoutingRuleSpec {
            id: self.id,
            priority: self.priority,
            enabled: self.enabled,
            name,
            match_domain_glob: self.match_domain_glob.filter(|s| !s.trim().is_empty()),
            match_mime_glob: self.match_mime_glob.filter(|s| !s.trim().is_empty()),
            match_ext_glob: self.match_ext_glob.filter(|s| !s.trim().is_empty()),
            match_url_regex: self.match_url_regex.filter(|s| !s.trim().is_empty()),
            min_size_bytes: self.min_size_bytes,
            max_size_bytes: self.max_size_bytes,
            target_dir,
            filename_template,
            category,
            priority_mode: self.priority_mode,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct UpdateRuleArgs {
    pub id: String,
    pub rule: RoutingRuleDto,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeleteRuleArgs {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RuleTestArgs {
    pub url: String,
    pub mime: Option<String>,
    pub filename: Option<String>,
    pub size_bytes: Option<u64>,
    pub candidate_rule: Option<RoutingRuleDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleTestView {
    pub matched: bool,
    pub rule_id: Option<String>,
    pub rule_name: Option<String>,
    pub resolved_dest_dir: String,
    pub resolved_filename: String,
    pub category: String,
    pub priority_mode: PriorityMode,
    pub validation_error: Option<String>,
}

impl From<RuleTestResponse> for RuleTestView {
    fn from(r: RuleTestResponse) -> Self {
        Self {
            matched: r.matched,
            rule_id: r.rule_id,
            rule_name: r.rule_name,
            resolved_dest_dir: r.resolved_dest_dir,
            resolved_filename: r.resolved_filename,
            category: r.category,
            priority_mode: r.priority_mode,
            validation_error: r.validation_error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AdaptiveThrottleDto {
    pub enabled: bool,
    pub spike_threshold_ms: u32,
    pub min_floor_bps: u64,
    pub detect_fullscreen: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ScheduleConfigDto {
    pub enabled: bool,
    pub slots: Vec<ScheduleSlot>,
    pub adaptive: AdaptiveThrottleDto,
}

impl From<ScheduleConfig> for ScheduleConfigDto {
    fn from(s: ScheduleConfig) -> Self {
        Self {
            enabled: s.enabled,
            slots: s.slots,
            adaptive: AdaptiveThrottleDto {
                enabled: s.adaptive.enabled,
                spike_threshold_ms: s.adaptive.spike_threshold_ms,
                min_floor_bps: s.adaptive.min_floor_bps,
                detect_fullscreen: s.adaptive.detect_fullscreen,
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SetInspectedArgs {
    pub id: Option<String>,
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
    pub priority_mode: dm_protocol::v1::PriorityMode,
    pub file_presence: FilePresence,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub completed_at: Option<i64>,
    /// Set while the daemon itself paused the download and will resume it.
    pub pause_reason: Option<PauseReason>,
    /// The id of its named queue; absent in the main queue.
    pub queue: Option<String>,
    /// Whether it is extracted when it is complete, if the user chose that for this download.
    pub extract: Option<bool>,
    /// Its number in the waiting line, from 1 on.
    pub line_place: Option<u32>,
    /// Its own speed limit in bytes per second.
    pub max_bps: Option<u64>,
    /// Absent: it is no torrent.
    pub torrent: Option<TorrentView>,
}

/// What a torrent does beside loading its bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TorrentView {
    pub activity: TorrentActivity,
    pub uploaded_bytes: u64,
    /// The sharing ends there. `0`: nothing is shared.
    pub share_goal_bytes: u64,
}

/// The name of an error as the daemon writes it, such as `INSUFFICIENT_DISK_SPACE`. The window
/// chooses its explanation by it.
pub fn code_name(code: dm_protocol::error::ErrorCode) -> String {
    match serde_json::to_value(code) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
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
            priority_mode: s.priority_mode,
            file_presence: s.file_presence,
            error_code: s.error_code.map(code_name),
            error_message: s.error_message,
            created_at: s.created_at,
            updated_at: s.updated_at,
            completed_at: s.completed_at,
            pause_reason: s.pause_reason,
            queue: s.queue,
            extract: s.extract,
            line_place: s.line_place,
            max_bps: s.max_bps,
            torrent: s.torrent.map(|torrent| TorrentView {
                activity: torrent.activity,
                uploaded_bytes: torrent.uploaded_bytes,
                share_goal_bytes: torrent.share_goal_bytes,
            }),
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
    /// In one of these states; none means in any state.
    #[serde(default)]
    pub states: Vec<DownloadState>,
    pub category: Option<String>,
    /// At least this large. A download of unknown size does not match.
    pub min_bytes: Option<u64>,
    /// Added at this time or later (Unix epoch milliseconds).
    pub created_after_ms: Option<i64>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AddUrlArgs {
    pub url: String,
    pub dest_dir: Option<String>,
    pub start_paused: Option<bool>,
    pub filename: Option<String>,
    /// A list, so that a name given twice is noticed.
    #[serde(default)]
    pub headers: Vec<HeaderDto>,
    pub expected_checksum: Option<ExpectedChecksumDto>,
    /// The only hosts that this download may contact. Absent: every host.
    pub allowed_hosts: Option<Vec<String>>,
    /// The user typed an address in the own network, or allowed it.
    pub allow_private_network: Option<bool>,
    /// The user allowed `ftp://`, which protects nothing.
    pub allow_plaintext_ftp: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExpectedChecksumDto {
    pub algo: ChecksumAlgo,
    pub hex: String,
}

/// One request header on its way between the add dialog and this process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HeaderDto {
    pub name: String,
    #[serde(with = "dm_protocol::redacted::wire_secret")]
    pub value: Redacted<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ParseCurlArgs {
    #[serde(with = "dm_protocol::redacted::wire_secret")]
    pub command: Redacted<String>,
}

/// What a pasted `curl` command contains, for the user to look at before anything is added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CurlImportView {
    pub url: String,
    pub headers: Vec<HeaderDto>,
    pub filename: Option<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddUrlResult {
    pub id: String,
    pub state: DownloadState,
    pub duplicate_of: Option<String>,
}

impl From<dm_protocol::v1::EnqueueResponse> for AddUrlResult {
    fn from(response: dm_protocol::v1::EnqueueResponse) -> Self {
        Self {
            id: response.id,
            state: response.state,
            duplicate_of: response.dedup_warning.map(|w| w.existing_id),
        }
    }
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
    /// Moves the download to this queue. `default` is the main one.
    pub queue: Option<String>,
    /// Puts it at this place of the waiting line.
    pub place: Option<LinePlace>,
    /// Its own speed limit in bytes per second, `0` for none.
    pub max_bps: Option<u64>,
    /// How many times the size of a torrent goes to others, `0` for nothing.
    pub seed_ratio: Option<f64>,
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

pub async fn delete_impl(sup: &Supervisor, args: DeleteArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let delete_file = args.delete_file.unwrap_or(false);
    let trash = args.trash.unwrap_or(false);
    with_client(sup, |c| async move {
        if trash {
            c.trash_download(&id).await
        } else {
            c.delete_download(&id, delete_file).await
        }
    })
    .await
}

pub async fn get_detail_impl(
    sup: &Supervisor,
    args: IdArgs,
) -> Result<DownloadDetailView, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.get_download(&id).await })
        .await
        .map(DownloadDetailView::from)
}

pub async fn get_peers_impl(
    sup: &Supervisor,
    args: IdArgs,
) -> Result<DownloadPeersView, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.download_peers(&id).await })
        .await
        .map(DownloadPeersView::from)
}

pub async fn verify_impl(sup: &Supervisor, args: VerifyArgs) -> Result<VerifyView, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let expected_hex = args
        .expected_hex
        .as_deref()
        .map(|h| validate_small_string("expected_hex", h))
        .transpose()?;
    let req = VerifyRequest {
        algo: args.algo,
        expected_hex,
        check_signature: args.check_signature,
        signature_path: None,
    };
    with_client(sup, |c| async move { c.verify(&id, &req).await })
        .await
        .map(|r| VerifyView {
            matched: r.matched,
            algo: r.algo,
            computed_hex: r.computed_hex,
            blake3_hex: r.blake3_hex,
            signature: r.signature.map(SignatureDto::from),
        })
}

pub async fn refresh_impl(
    sup: &Supervisor,
    args: RefreshArgs,
) -> Result<RefreshView, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let new_url = validate_url(&args.new_url)?;
    let referrer_url = args.referrer_url.as_deref().map(validate_url).transpose()?;
    let req = RefreshRequest {
        new_url,
        referrer_url,
        headers: BTreeMap::new(),
    };
    with_client(sup, |c| async move { c.refresh(&id, &req).await })
        .await
        .map(|r| RefreshView {
            id: r.id,
            verified_by: r.verified_by,
            state: r.state,
        })
}

pub async fn relink_impl(sup: &Supervisor, args: RelinkArgs) -> Result<RelinkView, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let new_path = validate_display_path(&args.new_path)?;
    let req = RelinkRequest {
        new_path,
        verify_blake3: args.verify_blake3.unwrap_or(true),
        move_file: false,
    };
    with_client(sup, |c| async move { c.relink(&id, &req).await })
        .await
        .map(|r| RelinkView {
            id: r.id,
            file_presence: r.file_presence,
            final_path: r.final_path,
        })
}

pub async fn get_settings_impl(sup: &Supervisor) -> Result<SettingsViewDto, CommandError> {
    with_client(sup, |c| async move { c.get_settings().await })
        .await
        .map(SettingsViewDto::from)
}

pub async fn update_settings_impl(
    sup: &Supervisor,
    patch: SettingsPatchDto,
) -> Result<SettingsViewDto, CommandError> {
    let default_dest_dir = patch
        .default_dest_dir
        .as_deref()
        .map(validate_display_path)
        .transpose()?;
    let overflow_dir = match &patch.overflow_dir {
        Some(Some(dir)) => Some(Some(validate_display_path(dir)?)),
        other => other.clone(),
    };
    let watch_dir = match &patch.watch_dir {
        Some(Some(dir)) => Some(Some(validate_display_path(dir)?)),
        other => other.clone(),
    };
    if let Some(n) = patch.max_concurrent_downloads
        && !(1..=16).contains(&n)
    {
        return Err(CommandError::Validation {
            message: "maxConcurrentDownloads must be between 1 and 16".to_owned(),
        });
    }
    if let Some(n) = patch.default_max_conns_per_download
        && !(1..=16).contains(&n)
    {
        return Err(CommandError::Validation {
            message: "defaultMaxConnsPerDownload must be between 1 and 16".to_owned(),
        });
    }
    if let Some(mb) = patch.write_buffer_mb
        && !(4..=32).contains(&mb)
    {
        return Err(CommandError::Validation {
            message: "writeBufferMb must be between 4 and 32".to_owned(),
        });
    }
    let req = SettingsPatch {
        default_dest_dir,
        max_concurrent_downloads: patch.max_concurrent_downloads,
        default_max_conns_per_download: patch.default_max_conns_per_download,
        write_buffer_mb: patch.write_buffer_mb,
        global_max_bps: patch.global_max_bps,
        http3_mode: patch.http3_mode,
        overwrite_existing: patch.overwrite_existing,
        sqlite_synchronous_full: patch.sqlite_synchronous_full,
        pause_on_metered: patch.pause_on_metered,
        keep_awake: patch.keep_awake,
        overflow_dir,
        queues: patch
            .queues
            .map(|all| all.into_iter().map(DownloadQueueSpec::from).collect()),
        watch_dir,
    };
    with_client(sup, |c| async move { c.update_settings(&req).await })
        .await
        .map(SettingsViewDto::from)
}

pub async fn list_rules_impl(sup: &Supervisor) -> Result<Vec<RoutingRuleDto>, CommandError> {
    with_client(sup, |c| async move { c.list_rules().await })
        .await
        .map(|list| list.into_iter().map(RoutingRuleDto::from).collect())
}

pub async fn create_rule_impl(
    sup: &Supervisor,
    rule: RoutingRuleDto,
) -> Result<RoutingRuleDto, CommandError> {
    let spec = rule.into_spec()?;
    with_client(sup, |c| async move { c.create_rule(&spec).await })
        .await
        .map(RoutingRuleDto::from)
}

pub async fn update_rule_impl(
    sup: &Supervisor,
    args: UpdateRuleArgs,
) -> Result<RoutingRuleDto, CommandError> {
    let id = validate_small_string("id", &args.id)?;
    let spec = args.rule.into_spec()?;
    with_client(sup, |c| async move { c.update_rule(&id, &spec).await })
        .await
        .map(RoutingRuleDto::from)
}

pub async fn delete_rule_impl(sup: &Supervisor, args: DeleteRuleArgs) -> Result<(), CommandError> {
    let id = validate_small_string("id", &args.id)?;
    with_client(sup, |c| async move { c.delete_rule(&id).await }).await
}

pub async fn test_routing_rule_impl(
    sup: &Supervisor,
    args: RuleTestArgs,
) -> Result<RuleTestView, CommandError> {
    let url = validate_url(&args.url)?;
    let candidate_rule = args
        .candidate_rule
        .map(RoutingRuleDto::into_spec)
        .transpose()?;
    let req = RuleTestRequest {
        url,
        mime: args.mime.filter(|s| !s.trim().is_empty()),
        filename: args.filename.filter(|s| !s.trim().is_empty()),
        size_bytes: args.size_bytes,
        candidate_rule,
    };
    with_client(sup, |c| async move { c.test_rule(&req).await })
        .await
        .map(RuleTestView::from)
}

pub async fn get_schedule_impl(sup: &Supervisor) -> Result<ScheduleConfigDto, CommandError> {
    with_client(sup, |c| async move { c.get_schedule().await })
        .await
        .map(ScheduleConfigDto::from)
}

pub async fn update_schedule_impl(
    sup: &Supervisor,
    dto: ScheduleConfigDto,
) -> Result<ScheduleConfigDto, CommandError> {
    if dto.slots.len() != 168 {
        return Err(CommandError::Validation {
            message: "schedule slots must contain exactly 168 entries (7 × 24)".to_owned(),
        });
    }
    if !(20..=500).contains(&dto.adaptive.spike_threshold_ms) {
        return Err(CommandError::Validation {
            message: "spikeThresholdMs must be between 20 and 500".to_owned(),
        });
    }
    let req = ScheduleConfig {
        enabled: dto.enabled,
        slots: dto.slots,
        adaptive: AdaptiveThrottleConfig {
            enabled: dto.adaptive.enabled,
            spike_threshold_ms: dto.adaptive.spike_threshold_ms,
            min_floor_bps: dto.adaptive.min_floor_bps.max(64 * 1024),
            detect_fullscreen: dto.adaptive.detect_fullscreen,
        },
    };
    with_client(sup, |c| async move { c.update_schedule(&req).await })
        .await
        .map(ScheduleConfigDto::from)
}

fn basket_label_from_url(raw_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(raw_url) {
        if let Some(seg) = parsed
            .path_segments()
            .and_then(|mut s| s.rfind(|part| !part.is_empty()))
        {
            return seg.chars().take(64).collect();
        }
        if let Some(host) = parsed.host_str() {
            return host.chars().take(64).collect();
        }
    }
    raw_url.chars().take(64).collect()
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
    let filter = ListFilter {
        states: args.states,
        category,
        min_bytes: args.min_bytes,
        created_after_ms: args.created_after_ms,
    };
    let page = with_client(sup, |c| async move {
        c.list_downloads(&filter, limit, cursor.as_deref()).await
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
    let url = validate_download_link(&args.url)?;
    let dest_dir = args
        .dest_dir
        .as_deref()
        .map(validate_display_path)
        .transpose()?;
    let filename = args
        .filename
        .as_deref()
        .map(validate_filename)
        .transpose()?;
    let headers = request_headers(args.headers)?;
    let expected_checksum = args.expected_checksum.map(checksum_spec).transpose()?;
    let allowed_hosts = args
        .allowed_hosts
        .as_deref()
        .map(normalize_allowed_hosts)
        .transpose()
        .map_err(|problem| CommandError::Validation {
            message: match problem {
                HostListProblem::Empty => "Enter at least one host, or none to allow all.",
                HostListProblem::TooMany => "A download can be limited to 16 hosts at most.",
                HostListProblem::InvalidHost => {
                    "Enter exact host names, without a scheme, port, path or wildcard."
                }
            }
            .to_owned(),
        })?;
    if allowed_hosts.is_some() && !health_supports_allowed_hosts(sup).await? {
        // An older daemon ignores the list, which would lift the user's limit without a word.
        return Err(CommandError::Validation {
            message: "The running daemon is too old to limit the hosts of a download.".to_owned(),
        });
    }
    let request = EnqueueRequest {
        url,
        referrer_url: None,
        source_title: None,
        headers,
        dest_dir,
        filename,
        priority_mode: dm_protocol::v1::PriorityMode::default(),
        expected_checksum,
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: args.allow_private_network.unwrap_or(false),
        start_paused: args.start_paused.unwrap_or(false),
        tags: Vec::new(),
        notes: None,
        allowed_hosts,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions {
            allow_plaintext_ftp: args.allow_plaintext_ftp.unwrap_or(false),
            ..Default::default()
        },
    };
    with_client(sup, |c| async move { c.enqueue(&request).await })
        .await
        .map(AddUrlResult::from)
}

async fn health_supports_allowed_hosts(sup: &Supervisor) -> Result<bool, CommandError> {
    with_client(sup, |c| async move { c.health().await })
        .await
        .map(|health| health.supports_allowed_hosts)
}

fn checksum_spec(wanted: ExpectedChecksumDto) -> Result<ChecksumSpec, CommandError> {
    let hex = wanted.hex.trim().to_ascii_lowercase();
    let digits = match wanted.algo {
        ChecksumAlgo::Md5 => 32,
        ChecksumAlgo::Blake3 | ChecksumAlgo::Sha256 => 64,
        ChecksumAlgo::Sha512 => 128,
    };
    if hex.len() != digits || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CommandError::Validation {
            message: format!("This checksum needs exactly {digits} hexadecimal digits."),
        });
    }
    Ok(ChecksumSpec {
        algo: wanted.algo,
        hex,
    })
}

fn request_headers(
    list: Vec<HeaderDto>,
) -> Result<BTreeMap<String, Redacted<String>>, CommandError> {
    let refused = |problem: &HeaderProblem| CommandError::Validation {
        message: match problem {
            HeaderProblem::Disallowed(name) => {
                format!("The header `{name}` cannot be set: Downdeck controls it itself.")
            }
            HeaderProblem::InvalidName => {
                "A header name is empty or contains a character that is not allowed.".to_owned()
            }
            HeaderProblem::InvalidValue => {
                "A header value contains a line break or another character that is not allowed."
                    .to_owned()
            }
            other => format!("The request headers are refused: {other}."),
        },
    };
    let mut headers = BTreeMap::new();
    for HeaderDto { name, value } in list {
        if headers.contains_key(&name) {
            return Err(refused(&HeaderProblem::Duplicate(name)));
        }
        headers.insert(name, value);
    }
    check_request_headers(&headers).map_err(|problem| refused(&problem))?;
    Ok(headers)
}

/// Reads a pasted `curl` command. Nothing is sent, started or added.
pub fn parse_curl_impl(args: &ParseCurlArgs) -> Result<CurlImportView, CommandError> {
    let request = read_curl_command(args.command.expose_secret()).map_err(|error| {
        CommandError::Validation {
            message: error.to_string(),
        }
    })?;
    Ok(CurlImportView {
        url: validate_url(&request.url)?,
        headers: request
            .headers
            .into_iter()
            .map(|(name, value)| HeaderDto { name, value })
            .collect(),
        filename: request.output_filename,
        warnings: request.warnings.iter().map(ToString::to_string).collect(),
    })
}

pub async fn recent_folders_impl(sup: &Supervisor) -> Result<Vec<String>, CommandError> {
    with_client(sup, |c| async move { c.recent_folders().await }).await
}

pub async fn diagnostics_impl(
    sup: &Supervisor,
    args: IdArgs,
) -> Result<DownloadDiagnostics, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.diagnose(&id).await }).await
}

pub async fn pause_impl(sup: &Supervisor, args: IdArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.pause(&id).await }).await
}

pub async fn resume_impl(sup: &Supervisor, args: ResumeArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let req = ResumeRequest {
        restart_from_zero: args.restart_from_zero.unwrap_or(false),
        queue: args
            .queue
            .map(|queue| validate_small_string("queue", &queue))
            .transpose()?,
        place: args.place,
        max_bps: args.max_bps,
        seed_ratio: args.seed_ratio.map(validate_seed_ratio).transpose()?,
    };
    if let Some(LinePlace::Before(other)) = &req.place {
        validate_download_id(other)?;
    }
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
    let label = basket_label_from_url(&args.url);
    let result = add_url_impl(&state.supervisor, args).await?;
    state.remember_filename(&result.id, &label);
    state.record_basket_item(BasketItemView {
        id: result.id.clone(),
        label,
        state: result.state,
    });
    Ok(result)
}

#[tauri::command]
pub async fn get_download_detail(
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<DownloadDetailView, CommandError> {
    get_detail_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn get_download_peers(
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<DownloadPeersView, CommandError> {
    get_peers_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn get_download_diagnostics(
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<DownloadDiagnostics, CommandError> {
    diagnostics_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn get_recent_folders(state: State<'_, AppState>) -> Result<Vec<String>, CommandError> {
    let folders = recent_folders_impl(&state.supervisor).await?;
    state.offer_recent_folders(&folders);
    Ok(folders)
}

#[tauri::command]
pub fn parse_curl_command(args: ParseCurlArgs) -> Result<CurlImportView, CommandError> {
    parse_curl_impl(&args)
}

#[tauri::command]
pub async fn verify_download(
    state: State<'_, AppState>,
    args: VerifyArgs,
) -> Result<VerifyView, CommandError> {
    verify_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn refresh_download(
    state: State<'_, AppState>,
    args: RefreshArgs,
) -> Result<RefreshView, CommandError> {
    refresh_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn relink_download(
    state: State<'_, AppState>,
    args: RelinkArgs,
) -> Result<RelinkView, CommandError> {
    relink_impl(&state.supervisor, args).await
}

/// Reveals a daemon-owned download path in the OS file manager strictly from Rust.
/// Accepts ONLY a validated `download_id` (never a raw path from JS).
#[tauri::command]
pub async fn reveal_in_folder<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let detail = with_client(
        &state.supervisor,
        |c| async move { c.get_download(&id).await },
    )
    .await?;
    let target = detail
        .summary
        .final_path
        .as_deref()
        .filter(|p| std::path::Path::new(p).exists())
        .or_else(|| {
            let d = detail.summary.dest_dir.as_str();
            std::path::Path::new(d).exists().then_some(d)
        })
        .ok_or_else(|| CommandError::Validation {
            message: "The file or destination folder no longer exists on disk.".to_owned(),
        })?
        .to_owned();
    app.opener()
        .reveal_item_in_dir(target)
        .map_err(|_| CommandError::Internal {
            message: "Could not reveal the file in the OS file manager.".to_owned(),
        })
}

/// The path of a file that may be opened: completed, still there, and without a failed signature.
///
/// # Errors
/// Returns [`CommandError::Validation`] with the reason.
pub fn openable_path(detail: DownloadDetail) -> Result<String, CommandError> {
    let refused = |message: &str| CommandError::Validation {
        message: message.to_owned(),
    };
    if detail
        .signature
        .is_some_and(|s| s.status == SignatureStatus::Failed)
    {
        return Err(refused(
            "The signature check of this file failed. It may have been changed, so it is not opened.",
        ));
    }
    if detail.summary.state != DownloadState::Completed {
        return Err(refused("Only completed downloads can be opened."));
    }
    detail
        .summary
        .final_path
        .filter(|p| std::path::Path::new(p).exists())
        .ok_or_else(|| refused("The file is not there any more. It was moved or deleted."))
}

/// Opens a completed, daemon-owned download path using the OS default handler strictly from Rust.
/// Accepts ONLY a validated `download_id` (never a raw path from JS).
#[tauri::command]
pub async fn open_file<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let detail = with_client(
        &state.supervisor,
        |c| async move { c.get_download(&id).await },
    )
    .await?;
    let path = openable_path(detail)?;
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|_| CommandError::Internal {
            message: "Could not open the file with the default application.".to_owned(),
        })
}

/// Opens the native file picker **from Rust** (for Relink) and returns a display path string only.
#[tauri::command]
pub async fn pick_file<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<PickDirectoryResult, CommandError> {
    let picked =
        tauri::async_runtime::spawn_blocking(move || app.dialog().file().blocking_pick_file())
            .await
            .map_err(|_| CommandError::Internal {
                message: "The file picker could not be opened.".to_owned(),
            })?;
    let path = picked
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned());
    if let Some(file) = &path {
        state.offer_picked_file(file);
    }
    Ok(PickDirectoryResult { path })
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<SettingsViewDto, CommandError> {
    get_settings_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn update_settings(
    state: State<'_, AppState>,
    patch: SettingsPatchDto,
) -> Result<SettingsViewDto, CommandError> {
    update_settings_impl(&state.supervisor, patch).await
}

#[tauri::command]
pub async fn list_rules(state: State<'_, AppState>) -> Result<Vec<RoutingRuleDto>, CommandError> {
    list_rules_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn create_rule(
    state: State<'_, AppState>,
    rule: RoutingRuleDto,
) -> Result<RoutingRuleDto, CommandError> {
    create_rule_impl(&state.supervisor, rule).await
}

#[tauri::command]
pub async fn update_rule(
    state: State<'_, AppState>,
    args: UpdateRuleArgs,
) -> Result<RoutingRuleDto, CommandError> {
    update_rule_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn delete_rule(
    state: State<'_, AppState>,
    args: DeleteRuleArgs,
) -> Result<(), CommandError> {
    delete_rule_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn test_routing_rule(
    state: State<'_, AppState>,
    args: RuleTestArgs,
) -> Result<RuleTestView, CommandError> {
    test_routing_rule_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn get_schedule(state: State<'_, AppState>) -> Result<ScheduleConfigDto, CommandError> {
    get_schedule_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn update_schedule(
    state: State<'_, AppState>,
    schedule: ScheduleConfigDto,
) -> Result<ScheduleConfigDto, CommandError> {
    update_schedule_impl(&state.supervisor, schedule).await
}

#[tauri::command]
pub fn set_inspected_download<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, AppState>,
    args: SetInspectedArgs,
) -> Result<(), CommandError> {
    let validated = args
        .id
        .as_deref()
        .map(validate_download_id)
        .transpose()?
        .map(str::to_owned);
    state.inspect(window.label(), validated);
    Ok(())
}

/// Runs off the main thread: Windows cannot create a web view while the main thread is in a command.
#[tauri::command(async)]
pub fn toggle_drop_basket<R: Runtime>(app: AppHandle<R>) -> bool {
    crate::window::toggle_drop_basket_window(&app)
}

#[tauri::command]
pub fn close_drop_basket<R: Runtime>(app: AppHandle<R>, state: State<'_, AppState>) {
    state.ui.set_drop_basket_enabled(false);
    let _ = state.ui.persist();
    crate::window::destroy_drop_basket_window(&app);
}

#[tauri::command]
pub async fn get_basket_recent(
    state: State<'_, AppState>,
) -> Result<BasketRecentView, CommandError> {
    let items = state
        .basket_recent
        .lock()
        .map(|list| list.clone())
        .unwrap_or_default();
    let global_bps = match stats_impl(&state.supervisor).await {
        Ok(s) => s.global_bps,
        Err(_) => 0,
    };
    Ok(BasketRecentView {
        items,
        global_bps,
        is_wayland: crate::window::is_wayland_session(),
        theme: state.ui.preferences().theme,
    })
}

#[tauri::command]
pub async fn get_save_prompt(state: State<'_, AppState>) -> Result<SavePromptView, CommandError> {
    save_prompt::view(&state).await
}

/// Opens the folder picker over the window that asks where to save.
#[tauri::command]
pub async fn pick_save_folder<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, AppState>,
) -> Result<PickDirectoryResult, CommandError> {
    let dialog = window.dialog().file().set_parent(&window);
    let path = blocking(move || Ok(dialog.blocking_pick_folder()))
        .await?
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned());
    if let Some(folder) = &path {
        save_prompt::picked(&state, folder);
    }
    Ok(PickDirectoryResult { path })
}

#[tauri::command]
pub async fn finish_save_prompt<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: FinishSaveArgs,
) -> Result<(), CommandError> {
    let stop_asking = args.stop_asking;
    let asked = state.save_prompt.open_ids();
    let finished = save_prompt::finish(&state, args).await;
    let open = state.save_prompt.open_ids();
    let answered = asked.into_iter().filter(|id| !open.contains(id)).collect();
    progress_window::follow(&app, answered);
    finished?;
    if stop_asking {
        let _ = app.emit("ask-where-to-save-changed", false);
    }
    save_prompt::close_if_done(&app);
    Ok(())
}

#[tauri::command]
pub async fn discard_save_prompt<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<(), CommandError> {
    let ids = state.save_prompt.open_ids();
    save_prompt::discard(&app, &state, &ids, true).await?;
    save_prompt::close_if_done(&app);
    Ok(())
}

#[tauri::command]
pub async fn get_progress_window(
    state: State<'_, AppState>,
) -> Result<ProgressWindowView, CommandError> {
    progress_window::view(&state).await
}

/// The window follows its content: height, title and the bar in the task bar.
#[tauri::command(async)]
pub fn arrange_progress_window<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    args: ArrangeProgressArgs,
) {
    let _ = window.set_title(&progress_window::clean_title(&args.title));
    let _ = window.set_progress_bar(progress_window::task_bar(args.percent, args.standing));
    let _ = crate::window::fit_progress_window(&window, args.height);
}

#[tauri::command]
pub fn set_progress_options<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: ProgressOptionsArgs,
) -> Result<(), CommandError> {
    let patch = UiPreferencesPatch {
        close_progress_when_done: args.close_when_done,
        show_progress: args.show,
        ..UiPreferencesPatch::default()
    };
    state
        .ui
        .apply_preferences_patch(patch)
        .map_err(|_| CommandError::Internal {
            message: "This choice could not be saved.".to_owned(),
        })?;
    if let Some(show) = args.show {
        let _ = app.emit("show-progress-changed", show);
    }
    Ok(())
}

/// Takes a download out of the progress window, or closes the window. The downloads go on.
#[tauri::command]
pub fn dismiss_progress<R: Runtime>(
    app: AppHandle<R>,
    args: SetInspectedArgs,
) -> Result<(), CommandError> {
    match args.id.as_deref().map(validate_download_id).transpose()? {
        Some(id) => progress_window::forget(&app, id),
        None => crate::window::destroy_progress_window(&app),
    }
    Ok(())
}

/// Runs off the main thread, see [`toggle_drop_basket`].
#[tauri::command(async)]
pub fn open_downdeck<R: Runtime>(app: AppHandle<R>) -> Result<(), CommandError> {
    crate::window::show_main_window(&app).map_err(|_| CommandError::Internal {
        message: "The window of Downdeck could not be opened.".to_owned(),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpeedLimitArgs {
    /// `None`: no limit.
    pub max_bps: Option<u64>,
}

/// The one setting that the progress window can change.
#[tauri::command]
pub async fn set_speed_limit(
    state: State<'_, AppState>,
    args: SpeedLimitArgs,
) -> Result<(), CommandError> {
    let patch = SettingsPatchDto {
        global_max_bps: Some(args.max_bps),
        ..SettingsPatchDto::default()
    };
    update_settings_impl(&state.supervisor, patch)
        .await
        .map(|_| ())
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
pub async fn delete_download(
    state: State<'_, AppState>,
    args: DeleteArgs,
) -> Result<(), CommandError> {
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
    let theme_changed = patch.theme;
    let shows_progress = patch.show_progress;
    let updated = state
        .ui
        .apply_preferences_patch(patch)
        .map_err(|_| CommandError::Internal {
            message: "UI preferences could not be saved.".to_owned(),
        })?;
    if let Some(silent) = silent_changed {
        crate::tray::set_silent_checked(&app, silent);
    }
    if let Some(theme) = theme_changed {
        let _ = app.emit("theme-changed", theme);
    }
    if shows_progress == Some(false) {
        crate::window::destroy_progress_window(&app);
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
    state: State<'_, AppState>,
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
    if let Some(folder) = &path {
        state.offer_picked_folder(folder);
    }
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

/// Free disk space on the volume of the download folder (Phase 10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskSpaceView {
    pub available_bytes: u64,
    pub fs_kind: String,
    pub low_space: bool,
}

/// Below this the app warns that the disk is nearly full.
const LOW_SPACE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Free disk space on the daemon's download folder, or on the one of the system while the daemon
/// does not answer. Takes no path, so the WebView cannot look at other places.
#[tauri::command]
pub async fn get_disk_space(state: State<'_, AppState>) -> Result<DiskSpaceView, CommandError> {
    // Without the settings the folder is not known, and another drive has another number.
    let settings =
        with_client(&state.supervisor, |c| async move { c.get_settings().await }).await?;
    let folder = Some(std::path::PathBuf::from(settings.default_dest_dir))
        .filter(|folder| folder.is_absolute())
        .or_else(dm_platform::user_downloads_dir);
    // A sleeping or a network drive may take seconds to answer.
    tauri::async_runtime::spawn_blocking(move || disk_space_of(&folder?))
        .await
        .ok()
        .flatten()
        .ok_or_else(|| CommandError::Internal {
            message: "Could not read free disk space.".to_owned(),
        })
}

/// The folder may not exist yet: the engine makes it for the first download.
fn disk_space_of(folder: &std::path::Path) -> Option<DiskSpaceView> {
    let existing = folder.ancestors().find(|path| path.is_dir())?;
    let volume = dm_platform::probe_volume(existing).ok()?;
    Some(DiskSpaceView {
        available_bytes: volume.available_bytes,
        fs_kind: format!("{:?}", volume.fs_kind),
        low_space: volume.available_bytes < LOW_SPACE_BYTES,
    })
}

#[cfg(test)]
mod disk_space_tests {
    use super::disk_space_of;

    #[test]
    fn a_folder_that_does_not_exist_yet_has_the_space_of_its_volume() {
        let root = tempfile::tempdir().expect("folder");
        let there = disk_space_of(root.path()).expect("space");
        let later = disk_space_of(&root.path().join("new/one/more")).expect("space");
        assert!(there.available_bytes > 0);
        assert_eq!(there.fs_kind, later.fs_kind);
        // A file is no folder to look at.
        let file = root.path().join("file");
        std::fs::write(&file, "x").expect("file");
        assert!(disk_space_of(&file).is_some());
    }
}

enum FetchUpdateError {
    RemoteNotFound,
    Other(CommandError),
}

async fn cleanup_update_download(
    sup: &Supervisor,
    id: &str,
    cancel_first: bool,
    path: Option<&str>,
) {
    if cancel_first {
        let cid = id.to_owned();
        let _ = with_client(sup, |c| async move {
            c.cancel(
                &cid,
                dm_protocol::v1::CancelRequest {
                    delete_partial: true,
                },
            )
            .await
        })
        .await;
    }
    if let Some(p) = path {
        let _ = std::fs::remove_file(p);
    }
    let did = id.to_owned();
    let _ = with_client(sup, |c| async move { c.delete_download(&did, true).await }).await;
}

async fn fetch_update_bytes_via_daemon(
    sup: &Supervisor,
    url: String,
    dest_dir: &std::path::Path,
) -> Result<Vec<u8>, FetchUpdateError> {
    let req = EnqueueRequest {
        url,
        referrer_url: None,
        source_title: Some("Downdeck Update Check".to_owned()),
        headers: BTreeMap::new(),
        dest_dir: Some(dest_dir.to_string_lossy().into_owned()),
        filename: None,
        priority_mode: PriorityMode::Sequential,
        expected_checksum: None,
        proxy: None,
        max_conns: Some(1),
        max_bps: None,
        allow_private_network: false,
        start_paused: false,
        tags: vec!["updater".to_owned()],
        notes: None,
        allowed_hosts: None,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions::default(),
    };
    let enq = with_client(sup, |c| async move { c.enqueue(&req).await })
        .await
        .map_err(FetchUpdateError::Other)?;
    let enq_id = enq.id;
    for _ in 0..80 {
        let id = enq_id.clone();
        let d = match with_client(sup, |c| async move { c.get_download(&id).await }).await {
            Ok(detail) => detail,
            Err(err) => {
                cleanup_update_download(sup, &enq_id, true, None).await;
                return Err(FetchUpdateError::Other(err));
            }
        };
        match d.summary.state {
            DownloadState::Completed => {
                let Some(path) = d.summary.final_path else {
                    cleanup_update_download(sup, &enq_id, false, None).await;
                    return Err(FetchUpdateError::Other(CommandError::Internal {
                        message: "update file missing final path".to_owned(),
                    }));
                };
                let Ok(meta) = std::fs::metadata(&path) else {
                    cleanup_update_download(sup, &enq_id, false, Some(&path)).await;
                    return Err(FetchUpdateError::Other(CommandError::Internal {
                        message: "could not stat downloaded update manifest".to_owned(),
                    }));
                };
                if meta.len() > 1024 * 1024 {
                    cleanup_update_download(sup, &enq_id, false, Some(&path)).await;
                    return Err(FetchUpdateError::Other(CommandError::Validation {
                        message: "update manifest exceeds 1 MiB limit".to_owned(),
                    }));
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    cleanup_update_download(sup, &enq_id, false, Some(&path)).await;
                    return Err(FetchUpdateError::Other(CommandError::Internal {
                        message: "could not read downloaded update manifest".to_owned(),
                    }));
                };
                cleanup_update_download(sup, &enq_id, false, Some(&path)).await;
                return Ok(bytes);
            }
            DownloadState::Failed => {
                let is_not_found =
                    d.summary.error_code == Some(dm_protocol::error::ErrorCode::NotFound);
                cleanup_update_download(sup, &enq_id, false, d.summary.final_path.as_deref()).await;
                if is_not_found {
                    return Err(FetchUpdateError::RemoteNotFound);
                }
                return Err(FetchUpdateError::Other(CommandError::DaemonUnavailable {
                    message: "Could not download the signed update manifest.".to_owned(),
                }));
            }
            DownloadState::Cancelled => {
                cleanup_update_download(sup, &enq_id, false, d.summary.final_path.as_deref()).await;
                return Err(FetchUpdateError::Other(CommandError::DaemonUnavailable {
                    message: "Update manifest download was cancelled.".to_owned(),
                }));
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(150)).await,
        }
    }
    cleanup_update_download(sup, &enq_id, true, None).await;
    Err(FetchUpdateError::Other(CommandError::DaemonUnavailable {
        message: "Timed out waiting for update manifest download.".to_owned(),
    }))
}

/// Checks for a signed release update **strictly through `downdeck-daemon`** (zero WebView HTTP,
/// zero background auto-checks on startup). Fails closed with zero network traffic when no
/// production minisign public key (`DOWNDECK_MINISIGN_PUBKEY`) is compiled in.
pub async fn check_for_updates_impl(
    sup: &Supervisor,
    dest_dir: &std::path::Path,
) -> Result<(crate::updater::UpdateCheckView, Option<(String, String)>), CommandError> {
    let current = env!("CARGO_PKG_VERSION").to_owned();
    let Some(pubkey) = crate::updater::release_minisign_pubkey() else {
        return Ok((
            crate::updater::UpdateCheckView {
                current_version: current,
                latest_version: None,
                update_available: false,
                released_at: None,
                notes: None,
                sha256: None,
                size_bytes: None,
                key_status: "unconfigured",
                message: "Signed release updates are not enabled in this pre-release build."
                    .to_owned(),
            },
            None,
        ));
    };

    let manifest_url = crate::updater::LATEST_MANIFEST_URL.to_owned();
    let sig_url = crate::updater::LATEST_SIG_URL.to_owned();
    let no_manifest = || {
        (
            crate::updater::UpdateCheckView {
                current_version: current.clone(),
                latest_version: None,
                update_available: false,
                released_at: None,
                notes: None,
                sha256: None,
                size_bytes: None,
                key_status: "release",
                message: "No published signed update manifest found yet.".to_owned(),
            },
            None,
        )
    };
    let raw_manifest = match fetch_update_bytes_via_daemon(sup, manifest_url, dest_dir).await {
        Ok(b) => b,
        Err(FetchUpdateError::RemoteNotFound) => return Ok(no_manifest()),
        Err(FetchUpdateError::Other(err)) => return Err(err),
    };
    let raw_sig = match fetch_update_bytes_via_daemon(sup, sig_url, dest_dir).await {
        Ok(b) => b,
        Err(FetchUpdateError::RemoteNotFound) => return Ok(no_manifest()),
        Err(FetchUpdateError::Other(err)) => return Err(err),
    };

    let sig_text = String::from_utf8(raw_sig).map_err(|_| CommandError::Validation {
        message: "update signature is not valid UTF-8".to_owned(),
    })?;
    let verified = crate::updater::verify_manifest_and_extract_artifact(
        &raw_manifest,
        &sig_text,
        pubkey,
        &current,
        crate::updater::current_platform_key(),
        crate::updater::PINNED_RELEASE_PREFIX,
    );
    match verified {
        Ok((manifest, artifact)) => Ok((
            crate::updater::UpdateCheckView {
                current_version: current,
                latest_version: Some(manifest.version),
                update_available: true,
                released_at: Some(manifest.released_at),
                notes: Some(manifest.notes),
                sha256: Some(artifact.sha256.clone()),
                size_bytes: artifact.size_bytes,
                key_status: "release",
                message: "A verified update is available.".to_owned(),
            },
            Some((artifact.url, artifact.sha256)),
        )),
        Err(crate::updater::UpdaterError::DowngradeOrEqual { offered, .. }) => Ok((
            crate::updater::UpdateCheckView {
                current_version: current,
                latest_version: Some(offered),
                update_available: false,
                released_at: None,
                notes: None,
                sha256: None,
                size_bytes: None,
                key_status: "release",
                message: "You are already on the latest version.".to_owned(),
            },
            None,
        )),
        Err(err) => Err(CommandError::Validation {
            message: err.to_string(),
        }),
    }
}

#[tauri::command]
pub async fn check_for_updates<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<crate::updater::UpdateCheckView, CommandError> {
    if let Ok(mut guard) = state.verified_update.lock() {
        *guard = None;
    }
    let dest_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|_| CommandError::Internal {
            message: "Could not resolve update cache directory.".to_owned(),
        })?
        .join("updates");
    let _ = std::fs::create_dir_all(&dest_dir);
    let (view, verified) = check_for_updates_impl(&state.supervisor, &dest_dir).await?;
    if let Ok(mut guard) = state.verified_update.lock() {
        *guard = verified.map(|(url, sha)| (url, sha, None));
    }
    Ok(view)
}

#[tauri::command]
pub async fn download_update(state: State<'_, AppState>) -> Result<AddUrlResult, CommandError> {
    if crate::updater::release_minisign_pubkey().is_none() {
        return Err(CommandError::Validation {
            message: "Signed release updates are not enabled in this pre-release build.".to_owned(),
        });
    }
    let (url, sha256) = state
        .verified_update
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|(u, s, _)| (u, s))
        .ok_or_else(|| CommandError::Validation {
            message: "No verified update is pending. Run Check for updates first.".to_owned(),
        })?;
    let req = EnqueueRequest {
        url,
        referrer_url: None,
        source_title: Some("Downdeck Update Installer".to_owned()),
        headers: BTreeMap::new(),
        dest_dir: None,
        filename: None,
        priority_mode: PriorityMode::NormalSegmented,
        expected_checksum: Some(dm_protocol::v1::ChecksumSpec {
            algo: ChecksumAlgo::Sha256,
            hex: sha256.clone(),
        }),
        proxy: None,
        max_conns: None,
        max_bps: None,
        allow_private_network: false,
        start_paused: false,
        tags: vec!["updater".to_owned()],
        notes: None,
        allowed_hosts: None,
        idempotency_key: None,
        scheme: dm_protocol::v1::SchemeOptions::default(),
    };
    let resp = with_client(&state.supervisor, |c| async move { c.enqueue(&req).await }).await?;
    if let Ok(mut guard) = state.verified_update.lock()
        && let Some(entry) = guard.as_mut()
    {
        entry.2 = Some(resp.id.clone());
    }
    Ok(AddUrlResult {
        id: resp.id,
        state: resp.state,
        duplicate_of: resp.dedup_warning.map(|w| w.existing_id),
    })
}

#[tauri::command]
pub async fn open_downloaded_update<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<(), CommandError> {
    if crate::updater::release_minisign_pubkey().is_none() {
        return Err(CommandError::Validation {
            message: "Signed release updates are not enabled in this pre-release build.".to_owned(),
        });
    }
    let (expected_sha, dl_id) = state
        .verified_update
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .and_then(|(_, sha, id)| id.map(|i| (sha, i)))
        .ok_or_else(|| CommandError::Validation {
            message: "No downloaded update is ready to open.".to_owned(),
        })?;
    let id_detail = dl_id.clone();
    let detail = with_client(&state.supervisor, |c| async move {
        c.get_download(&id_detail).await
    })
    .await?;
    if detail.summary.state != DownloadState::Completed {
        return Err(CommandError::Validation {
            message: "Update installer download has not completed yet.".to_owned(),
        });
    }
    let path = detail
        .summary
        .final_path
        .filter(|p| std::path::Path::new(p).is_file())
        .ok_or_else(|| CommandError::Validation {
            message: "Update installer file is missing on disk.".to_owned(),
        })?;
    let req = VerifyRequest {
        algo: Some(ChecksumAlgo::Sha256),
        expected_hex: Some(expected_sha),
        ..VerifyRequest::default()
    };
    let verify = with_client(&state.supervisor, |c| async move {
        c.verify(&dl_id, &req).await
    })
    .await?;
    if !verify.matched {
        return Err(CommandError::Validation {
            message: "Update installer SHA-256 verification failed; refusing to open.".to_owned(),
        });
    }
    app.opener()
        .open_path(path, None::<&str>)
        .map_err(|_| CommandError::Internal {
            message: "Could not launch the update installer.".to_owned(),
        })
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

// ---------------------------------------------------------------------------------------------
// Browser Integration — explicit opt-in Native Messaging host registrar (ADR-012 M3.4)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NativeHostBrowsersArgs {
    #[serde(default)]
    pub browsers: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NativeHostInstallArgs {
    #[serde(default)]
    pub browsers: Option<Vec<String>>,
    #[serde(default)]
    pub force_replace_foreign: Option<bool>,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NativeHostUninstallArgs {
    #[serde(default)]
    pub browsers: Option<Vec<String>>,
    pub confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeHostStatusRowView {
    pub browser: String,
    pub state: String,
    pub detail: String,
    pub host_path: Option<String>,
    pub mode: Option<String>,
    pub manifest_path: Option<String>,
    pub registry_key: Option<String>,
    /// The browser is in one of the usual places on this computer.
    pub on_this_computer: bool,
    /// This build of the connector lets an extension of this browser in.
    /// How the extension gets into this browser: from its `store`, by hand from a folder (`manual`), or
    /// not yet (`none`).
    pub extension: String,
    /// When the extension last reached the connector. A registration alone connects nothing.
    pub last_contact_ms: Option<u64>,
    /// Browsers that use the same registration, so they are connected and disconnected together.
    pub shared_with: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeHostPlanView {
    pub mode: String,
    pub host_target_path: String,
    pub actions: Vec<String>,
    pub replaces_existing: Vec<String>,
    pub skipped_foreign: Vec<String>,
    pub unsupported_sandboxes: Vec<String>,
    pub applied: bool,
}

fn parse_browsers_opt(
    raw: Option<Vec<String>>,
) -> Result<Vec<dm_native_host::register::BrowserKind>, CommandError> {
    use dm_native_host::register::BrowserKind;
    let Some(list) = raw else {
        return Ok(BrowserKind::ALL.to_vec());
    };
    if list.is_empty() {
        return Err(CommandError::Validation {
            message: "Select at least one browser.".to_owned(),
        });
    }
    let mut out = Vec::with_capacity(list.len());
    for item in list {
        let parsed = BrowserKind::parse(&item).map_err(|e| CommandError::Validation {
            message: e.to_string(),
        })?;
        if !out.contains(&parsed) {
            out.push(parsed);
        }
    }
    Ok(out)
}

fn format_plan_action(action: &dm_native_host::register::PlanAction) -> String {
    use dm_native_host::register::PlanAction;
    match action {
        PlanAction::CopyHost { src, dst } => format!("Copy host {src} → {dst}"),
        PlanAction::WriteSideConfig { path, daemon_exe } => {
            format!("Write side-config {path} (daemon: {daemon_exe})")
        }
        PlanAction::WriteManifest { browser, path } => {
            format!("Write {} manifest {path}", browser.as_str())
        }
        PlanAction::SetRegistryValue { key, manifest_path } => {
            format!("Set HKCU\\{key} = {manifest_path}")
        }
        PlanAction::DeleteManifest { browser, path } => {
            format!("Delete {} manifest {path}", browser.as_str())
        }
        PlanAction::DeleteRegistryKey { key } => format!("Delete HKCU\\{key}"),
        PlanAction::RemoveHostIfUnused { path } => format!("Remove unused host {path}"),
    }
}

pub(crate) fn registration_mode_from_app(
    mode: &dm_platform::AppMode,
) -> dm_native_host::register::RegistrationMode {
    match mode {
        dm_platform::AppMode::Portable(root) => {
            dm_native_host::register::RegistrationMode::Portable(root.clone())
        }
        dm_platform::AppMode::Standard => dm_native_host::register::RegistrationMode::Standard,
    }
}

fn build_install_opts(
    browsers: Vec<dm_native_host::register::BrowserKind>,
    mode: dm_native_host::register::RegistrationMode,
    force_replace_foreign: bool,
) -> Result<dm_native_host::register::InstallOptions, CommandError> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::PathBuf::from))
        .ok_or_else(|| CommandError::Internal {
            message: "Could not locate application directory.".to_owned(),
        })?;
    Ok(dm_native_host::register::InstallOptions {
        browsers,
        mode,
        host_source_exe: exe_dir.join(dm_native_host::register::host_binary_name()),
        daemon_exe: exe_dir.join(dm_native_host::register::daemon_binary_name()),
        manifest_dir_override: None,
        extra_extension_ids: Vec::new(),
        force_replace_foreign,
    })
}

fn map_status_row(
    row: dm_native_host::register::BrowserStatusRow,
    all: &[dm_native_host::register::BrowserStatusRow],
    home: &std::path::Path,
) -> NativeHostStatusRowView {
    use dm_native_host::{browsers, register::TargetStatus};
    let last_contact_ms = match &row.status {
        TargetStatus::Installed { host_path, .. } => {
            browsers::last_contact(std::path::Path::new(host_path), row.browser)
        }
        _ => None,
    }
    .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
    .and_then(|age| u64::try_from(age.as_millis()).ok());
    // On Windows the registry value is the entry, and several of them name one file.
    let entry = |r: &dm_native_host::register::BrowserStatusRow| {
        r.registry_key.clone().or_else(|| r.manifest_path.clone())
    };
    let shared_with = all
        .iter()
        .filter(|other| other.browser != row.browser)
        .filter(|other| entry(other).is_some() && entry(other) == entry(&row))
        .map(|other| other.browser.as_str().to_owned())
        .collect();
    let on_this_computer = browsers::is_on_this_computer(row.browser, home);
    let extension = if browsers::store_page(row.browser).is_some() {
        "store"
    } else if !row.browser.is_firefox() && crate::extension_files::is_available() {
        "manual"
    } else {
        "none"
    };
    let (state, detail, host_path, mode) = match row.status {
        TargetStatus::Absent => ("absent", "Not registered".to_owned(), None, None),
        TargetStatus::Installed {
            host_path,
            mode,
            version_ok: _,
        } => (
            "installed",
            format!("Registered ({mode})"),
            Some(host_path),
            Some(mode),
        ),
        TargetStatus::Stale { reason } => ("stale", reason, None, None),
        TargetStatus::Foreign { description } => (
            "foreign",
            format!("Managed by another application: {description}"),
            None,
            None,
        ),
        TargetStatus::UnsupportedSandbox { kind, guidance } => (
            "unsupported_sandbox",
            format!("{kind}: {guidance}"),
            None,
            None,
        ),
    };
    NativeHostStatusRowView {
        browser: row.browser.as_str().to_owned(),
        state: state.to_owned(),
        detail,
        host_path,
        mode,
        manifest_path: row.manifest_path,
        registry_key: row.registry_key,
        on_this_computer,
        extension: extension.to_owned(),
        last_contact_ms,
        shared_with,
    }
}

fn map_plan_view(
    plan: dm_native_host::register::RegistrationPlan,
    applied: bool,
) -> NativeHostPlanView {
    let mode = match plan.mode {
        dm_native_host::register::RegistrationMode::Standard => "standard".to_owned(),
        dm_native_host::register::RegistrationMode::Portable(_) => "portable".to_owned(),
    };
    NativeHostPlanView {
        mode,
        host_target_path: plan.host_target_path,
        actions: plan.actions.iter().map(format_plan_action).collect(),
        replaces_existing: plan.replaces_existing,
        skipped_foreign: plan.skipped_foreign,
        unsupported_sandboxes: plan.unsupported_sandboxes,
        applied,
    }
}

/// Pure testable status helper (never touches secrets or daemon tokens).
pub fn native_host_status_impl(
    browsers: Option<Vec<String>>,
    home: &std::path::Path,
    manifest_dir_override: Option<&std::path::Path>,
) -> Result<Vec<NativeHostStatusRowView>, CommandError> {
    let parsed = parse_browsers_opt(browsers)?;
    let reg = dm_native_host::register::SystemRegistry;
    let all = dm_native_host::register::inspect_status(
        &dm_native_host::register::BrowserKind::ALL,
        home,
        manifest_dir_override,
        &reg,
    );
    Ok(all
        .iter()
        .filter(|row| parsed.contains(&row.browser))
        .map(|row| map_status_row(row.clone(), &all, home))
        .collect())
}

#[tauri::command]
pub async fn native_host_status(
    args: Option<NativeHostBrowsersArgs>,
) -> Result<Vec<NativeHostStatusRowView>, CommandError> {
    let browsers = args.and_then(|a| a.browsers);
    let home =
        dm_native_host::register::current_home_dir().ok_or_else(|| CommandError::Internal {
            message: "Could not resolve user home directory.".to_owned(),
        })?;
    tauri::async_runtime::spawn_blocking(move || native_host_status_impl(browsers, &home, None))
        .await
        .map_err(|_| CommandError::Internal {
            message: "Could not inspect browser integration status.".to_owned(),
        })?
}

#[tauri::command]
pub async fn native_host_install_plan(
    state: State<'_, AppState>,
    args: Option<NativeHostBrowsersArgs>,
) -> Result<NativeHostPlanView, CommandError> {
    let browsers = parse_browsers_opt(args.and_then(|a| a.browsers))?;
    let mode = registration_mode_from_app(state.supervisor.app_mode());
    let opts = build_install_opts(browsers, mode, false)?;
    let home =
        dm_native_host::register::current_home_dir().ok_or_else(|| CommandError::Internal {
            message: "Could not resolve user home directory.".to_owned(),
        })?;
    tauri::async_runtime::spawn_blocking(move || {
        let reg = dm_native_host::register::SystemRegistry;
        dm_native_host::register::plan_install(&opts, &home, &reg)
            .map(|p| map_plan_view(p, false))
            .map_err(|e| CommandError::Validation {
                message: e.to_string(),
            })
    })
    .await
    .map_err(|_| CommandError::Internal {
        message: "Could not build browser integration plan.".to_owned(),
    })?
}

#[tauri::command]
pub async fn native_host_install(
    state: State<'_, AppState>,
    args: NativeHostInstallArgs,
) -> Result<NativeHostPlanView, CommandError> {
    if !args.confirmed {
        return Err(CommandError::Validation {
            message: "Browser integration requires explicit confirmation.".to_owned(),
        });
    }
    let browsers = parse_browsers_opt(args.browsers)?;
    let mode = registration_mode_from_app(state.supervisor.app_mode());
    let opts = build_install_opts(browsers, mode, args.force_replace_foreign.unwrap_or(false))?;
    let home =
        dm_native_host::register::current_home_dir().ok_or_else(|| CommandError::Internal {
            message: "Could not resolve user home directory.".to_owned(),
        })?;
    tauri::async_runtime::spawn_blocking(move || {
        let reg = dm_native_host::register::SystemRegistry;
        dm_native_host::register::apply_install(&opts, &home, &reg)
            .map(|p| map_plan_view(p, true))
            .map_err(|e| CommandError::Validation {
                message: e.to_string(),
            })
    })
    .await
    .map_err(|_| CommandError::Internal {
        message: "Could not install browser integration.".to_owned(),
    })?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtensionFolderView {
    /// For display and for the clipboard only. No command takes it back.
    pub path: String,
}

/// Shows the log of the download service in the file manager. Takes nothing from the web view.
#[tauri::command]
pub async fn open_log_folder<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<(), CommandError> {
    let folder = state.supervisor.logs_dir();
    let file = folder.join("downdeck.log");
    let shown = if file.is_file() { file } else { folder };
    app.opener()
        .reveal_item_in_dir(&shown)
        .map_err(|_| CommandError::Internal {
            message: "The folder with the log could not be opened.".to_owned(),
        })
}

/// Writes the extension that the application carries into its folder and shows the folder in the file
/// manager. Takes nothing from the web view.
#[tauri::command]
pub async fn open_extension_folder<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
) -> Result<ExtensionFolderView, CommandError> {
    let failed = || CommandError::Internal {
        message: "The folder with the extension could not be opened.".to_owned(),
    };
    if !crate::extension_files::is_available() {
        return Err(failed());
    }
    let home = dm_native_host::register::current_home_dir().ok_or_else(failed)?;
    let mode = registration_mode_from_app(state.supervisor.app_mode());
    let folder = crate::extension_files::folder(&mode, &home);
    let target = folder.clone();
    tauri::async_runtime::spawn_blocking(move || crate::extension_files::put(&target))
        .await
        .map_err(|_| failed())?
        .map_err(|_| failed())?;
    app.opener()
        .reveal_item_in_dir(&folder)
        .map_err(|_| failed())?;
    Ok(ExtensionFolderView {
        path: folder.to_string_lossy().into_owned(),
    })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExtensionStoreArgs {
    pub browser: String,
}

/// Opens the page of the extension in the store. The address is compiled in.
#[tauri::command]
pub async fn open_extension_store<R: Runtime>(
    app: AppHandle<R>,
    args: ExtensionStoreArgs,
) -> Result<(), CommandError> {
    let page = parse_browsers_opt(Some(vec![args.browser]))?
        .first()
        .and_then(|browser| dm_native_host::browsers::store_page(*browser))
        .ok_or_else(|| CommandError::Validation {
            message: "The extension for this browser is not published yet.".to_owned(),
        })?;
    app.opener()
        .open_url(page, None::<&str>)
        .map_err(|_| CommandError::Internal {
            message: "The page of the store could not be opened.".to_owned(),
        })
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePageArgs {
    pub version: String,
}

/// The page of a version of Downdeck. The version comes from the web view, so it has to be one.
fn release_page(version: &str) -> Result<String, CommandError> {
    crate::updater::is_strictly_newer(version, version).map_err(|_| CommandError::Validation {
        message: "This is not a version of Downdeck.".to_owned(),
    })?;
    Ok(format!(
        "{}tag/v{version}",
        crate::updater::PINNED_RELEASE_PREFIX
    ))
}

#[tauri::command]
pub async fn open_release_page<R: Runtime>(
    app: AppHandle<R>,
    args: ReleasePageArgs,
) -> Result<(), CommandError> {
    app.opener()
        .open_url(release_page(&args.version)?, None::<&str>)
        .map_err(|_| CommandError::Internal {
            message: "The page could not be opened.".to_owned(),
        })
}

#[tauri::command]
pub async fn native_host_uninstall(
    state: State<'_, AppState>,
    args: NativeHostUninstallArgs,
) -> Result<NativeHostPlanView, CommandError> {
    if !args.confirmed {
        return Err(CommandError::Validation {
            message: "Removing browser integration requires explicit confirmation.".to_owned(),
        });
    }
    let browsers = parse_browsers_opt(args.browsers)?;
    let mode = match state.supervisor.app_mode() {
        dm_platform::AppMode::Portable(_) => "portable".to_owned(),
        dm_platform::AppMode::Standard => "standard".to_owned(),
    };
    let home =
        dm_native_host::register::current_home_dir().ok_or_else(|| CommandError::Internal {
            message: "Could not resolve user home directory.".to_owned(),
        })?;
    tauri::async_runtime::spawn_blocking(move || {
        let reg = dm_native_host::register::SystemRegistry;
        dm_native_host::register::apply_uninstall(&browsers, &home, None, &reg)
            .map(|(actions, skipped)| NativeHostPlanView {
                mode,
                host_target_path: String::new(),
                actions: actions.iter().map(format_plan_action).collect(),
                replaces_existing: Vec::new(),
                skipped_foreign: skipped,
                unsupported_sandboxes: Vec::new(),
                applied: true,
            })
            .map_err(|e| CommandError::Validation {
                message: e.to_string(),
            })
    })
    .await
    .map_err(|_| CommandError::Internal {
        message: "Could not uninstall browser integration.".to_owned(),
    })?
}

// ============================================================================
// Phase 4 M4.4 — Sidecars, Automation Settings, Vault, Extract, Preview, Power, Clipboard
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SidecarNameArgs {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InstallSidecarArgs {
    pub name: String,
    pub variant: String,
    pub license_accepted: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ApproveSidecarPathArgs {
    pub name: String,
    pub path: String,
    pub variant: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VaultSetArgs {
    pub kind: String,
    #[serde(with = "dm_protocol::redacted::wire_secret")]
    pub secret: dm_protocol::Redacted<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VaultDeleteArgs {
    pub kind: String,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ExtractArgs {
    pub id: String,
    #[serde(default, with = "dm_protocol::redacted::wire_secret_opt")]
    pub password: Option<dm_protocol::Redacted<String>>,
    pub delete_archive: Option<bool>,
    /// Work on a video or sound file instead.
    pub media: Option<dm_protocol::v1::MediaRecipe>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PowerActionArgs {
    pub action: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ClipboardMonitorArgs {
    pub enabled: bool,
}

#[tauri::command]
pub async fn list_sidecars(
    state: State<'_, AppState>,
) -> Result<Vec<dm_protocol::v1::SidecarStatusDto>, CommandError> {
    with_client(
        &state.supervisor,
        |c| async move { c.list_sidecars().await },
    )
    .await
}

pub fn validate_sidecar_name(raw: &str) -> Result<String, CommandError> {
    match raw {
        "yt-dlp" | "deno" | "node" | "ffmpeg" | "7z" | "unrar" => Ok(raw.to_owned()),
        _ => Err(CommandError::Validation {
            message: "Invalid sidecar name (expected yt-dlp, deno, node, ffmpeg, 7z, or unrar)."
                .to_owned(),
        }),
    }
}

/// Only the tools the daemon installs itself have updates and a previous version.
pub fn validate_managed_sidecar_name(raw: &str) -> Result<String, CommandError> {
    match raw {
        "yt-dlp" | "deno" => Ok(raw.to_owned()),
        _ => Err(CommandError::Validation {
            message: "Only yt-dlp and deno have managed updates.".to_owned(),
        }),
    }
}

fn validate_vault_kind(raw: &str) -> Result<String, CommandError> {
    match raw {
        "virustotal_api_key" | "webhook" | "archive_password" | "s3_access_key"
        | "s3_secret_key" | "hf_token" | "github_token" | "ssh_private_key" | "ssh_passphrase"
        | "sftp_password" | "ftp_password" | "proxy_password" | "site_login" => Ok(raw.to_owned()),
        _ => Err(CommandError::Validation {
            message: "Invalid vault secret kind.".to_owned(),
        }),
    }
}

/// Validates and atomically consumes a one-shot armed power action placed by a real daemon
/// `QueueDrainedPowerAction` event. Un-armed or mismatched WebView calls are refused.
pub fn take_armed_power_action(
    slot: &std::sync::Mutex<Option<dm_protocol::v1::SessionPowerActionDto>>,
    requested_raw: &str,
) -> Result<dm_platform::SystemPowerAction, CommandError> {
    let requested = match requested_raw.to_ascii_lowercase().as_str() {
        "sleep" => dm_protocol::v1::SessionPowerActionDto::Sleep,
        "shutdown" => dm_protocol::v1::SessionPowerActionDto::Shutdown,
        _ => {
            return Err(CommandError::Validation {
                message: "Expected sleep or shutdown.".to_owned(),
            });
        }
    };
    let mut guard = slot.lock().map_err(|_| CommandError::Internal {
        message: "Power countdown state unavailable.".to_owned(),
    })?;
    let armed = guard.ok_or_else(|| CommandError::Validation {
        message: "No power action countdown is currently armed by the daemon.".to_owned(),
    })?;
    if armed != requested {
        return Err(CommandError::Validation {
            message: "Requested power action does not match the armed countdown.".to_owned(),
        });
    }
    *guard = None;
    Ok(match armed {
        dm_protocol::v1::SessionPowerActionDto::Sleep => dm_platform::SystemPowerAction::Sleep,
        dm_protocol::v1::SessionPowerActionDto::Shutdown => {
            dm_platform::SystemPowerAction::Shutdown
        }
        dm_protocol::v1::SessionPowerActionDto::None => {
            return Err(CommandError::Validation {
                message: "No power action countdown is currently armed by the daemon.".to_owned(),
            });
        }
    })
}

#[tauri::command]
pub async fn install_sidecar(
    state: State<'_, AppState>,
    args: InstallSidecarArgs,
) -> Result<dm_protocol::v1::SidecarStatusDto, CommandError> {
    let name = validate_sidecar_name(&args.name)?;
    if !args.license_accepted {
        return Err(CommandError::Validation {
            message: "Please accept the sidecar license disclosure before installing.".to_owned(),
        });
    }
    let req = dm_protocol::v1::SidecarInstallRequest {
        variant: args.variant,
        license_accepted: args.license_accepted,
        // Only the sources that the daemon knows. The web view must not name another one.
        binary_url: None,
        checksums_url: None,
        asset_name: None,
        version: args.version,
    };
    with_client(&state.supervisor, move |c| async move {
        c.install_sidecar(&name, &req).await
    })
    .await
}

#[tauri::command]
pub async fn approve_sidecar_path(
    state: State<'_, AppState>,
    args: ApproveSidecarPathArgs,
) -> Result<dm_protocol::v1::SidecarStatusDto, CommandError> {
    let name = validate_sidecar_name(&args.name)?;
    if !state.is_picked_file(&args.path) {
        return Err(CommandError::Validation {
            message: "Choose the program in the file window first.".to_owned(),
        });
    }
    let candidate = std::path::PathBuf::from(&args.path);
    let meta = std::fs::symlink_metadata(&candidate).map_err(|_| CommandError::Validation {
        message: "Selected sidecar path does not exist or is unreadable.".to_owned(),
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(CommandError::Validation {
            message: "Selected sidecar path must be a regular non-symlink file.".to_owned(),
        });
    }
    let canonical = candidate
        .canonicalize()
        .map_err(|_| CommandError::Validation {
            message: "Could not canonicalize selected sidecar path.".to_owned(),
        })?;
    let req = dm_protocol::v1::SidecarApprovePathRequest {
        path: canonical.to_string_lossy().into_owned(),
        variant: args.variant,
    };
    with_client(&state.supervisor, move |c| async move {
        c.approve_sidecar_path(&name, &req).await
    })
    .await
}

#[tauri::command]
pub async fn remove_sidecar(
    state: State<'_, AppState>,
    args: SidecarNameArgs,
) -> Result<(), CommandError> {
    let name = validate_sidecar_name(&args.name)?;
    with_client(&state.supervisor, move |c| async move {
        c.remove_sidecar(&name).await
    })
    .await
}

/// Asks the daemon for the latest release. Installs nothing.
#[tauri::command]
pub async fn check_sidecar_update(
    state: State<'_, AppState>,
    args: SidecarNameArgs,
) -> Result<dm_protocol::v1::SidecarUpdateDto, CommandError> {
    // Downdeck itself is only looked up. Nothing installs it.
    let name = match args.name.as_str() {
        "downdeck" => args.name,
        name => validate_managed_sidecar_name(name)?,
    };
    with_client(&state.supervisor, move |c| async move {
        c.check_sidecar_update(&name).await
    })
    .await
}

#[tauri::command]
pub async fn rollback_sidecar(
    state: State<'_, AppState>,
    args: SidecarNameArgs,
) -> Result<dm_protocol::v1::SidecarStatusDto, CommandError> {
    let name = validate_managed_sidecar_name(&args.name)?;
    with_client(&state.supervisor, move |c| async move {
        c.rollback_sidecar(&name).await
    })
    .await
}

#[tauri::command]
pub async fn get_postproc_settings(
    state: State<'_, AppState>,
) -> Result<dm_protocol::v1::PostProcSettingsView, CommandError> {
    with_client(&state.supervisor, |c| async move {
        c.get_postproc_settings().await
    })
    .await
}

/// What to ask before `wanted` makes the daemon start a program that `now` does not start. The web
/// view shows content from the internet, so its word alone is not enough.
fn question_for_program(
    now: &dm_protocol::v1::PostProcSettingsDto,
    wanted: &dm_protocol::v1::PostProcSettingsDto,
) -> Option<String> {
    let mut programs = Vec::new();
    let hook = &wanted.hook;
    let same_hook = now.hook.enabled
        && now.hook.executable == hook.executable
        && now.hook.args_template == hook.args_template;
    if hook.enabled && !same_hook {
        programs.push(hook.executable.clone());
        programs.extend(hook.args_template.iter().map(|arg| format!("    {arg}")));
    }
    if let Some(scanner) = &wanted.av.executable
        && wanted.av.enabled
        && !(now.av.enabled && now.av.executable.as_ref() == Some(scanner))
    {
        programs.push(scanner.clone());
    }
    (!programs.is_empty()).then(|| {
        format!(
            "Let Downdeck run this program after each download?\n\n{}",
            programs.join("\n")
        )
    })
}

#[tauri::command]
pub async fn update_postproc_settings<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    state: State<'_, AppState>,
    settings: dm_protocol::v1::PostProcSettingsDto,
) -> Result<dm_protocol::v1::PostProcSettingsView, CommandError> {
    let now = with_client(&state.supervisor, |c| async move {
        c.get_postproc_settings().await
    })
    .await?
    .settings;
    if let Some(question) = question_for_program(&now, &settings) {
        let dialog = window
            .dialog()
            .message(question)
            .title("Downdeck")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Allow".to_owned(),
                "Cancel".to_owned(),
            ))
            .parent(&window);
        if !blocking(move || Ok(dialog.blocking_show())).await? {
            return Err(CommandError::Validation {
                message: "Nothing was changed, because the program was not allowed.".to_owned(),
            });
        }
    }
    with_client(&state.supervisor, move |c| async move {
        c.update_postproc_settings(&settings).await
    })
    .await
}

#[tauri::command]
pub async fn vault_set_secret(
    state: State<'_, AppState>,
    args: VaultSetArgs,
) -> Result<(), CommandError> {
    let kind = validate_vault_kind(&args.kind)?;
    if args.secret.expose_secret().is_empty() {
        return Err(CommandError::Validation {
            message: "Secret value must not be empty.".to_owned(),
        });
    }
    let req = dm_protocol::v1::VaultWriteRequest {
        secret: args.secret,
        label: args.label,
    };
    with_client(&state.supervisor, move |c| async move {
        c.vault_set(&kind, &req).await
    })
    .await
}

#[tauri::command]
pub async fn vault_delete_secret(
    state: State<'_, AppState>,
    args: VaultDeleteArgs,
) -> Result<(), CommandError> {
    let kind = validate_vault_kind(&args.kind)?;
    let label = args.label;
    with_client(&state.supervisor, move |c| async move {
        c.vault_delete(&kind, label.as_deref()).await
    })
    .await
}

#[tauri::command]
pub async fn extract_download(
    state: State<'_, AppState>,
    args: ExtractArgs,
) -> Result<dm_protocol::v1::ExtractDownloadResponse, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let req = dm_protocol::v1::ExtractDownloadRequest {
        password: args.password,
        delete_archive: args.delete_archive.unwrap_or(false),
        media: args.media,
        background: true,
    };
    with_client(&state.supervisor, move |c| async move {
        c.extract_download(&id, &req).await
    })
    .await
}

/// Strictly ID-only media preview command: NEVER accepts a file path or player path from WebView.
#[tauri::command]
pub async fn preview_media<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let preview = with_client(&state.supervisor, move |c| async move {
        c.preview_download(&id).await
    })
    .await?;

    let media_path = std::path::PathBuf::from(&preview.path);
    if !media_path.is_file() {
        return Err(CommandError::Validation {
            message: "Media file is not available on disk yet.".to_owned(),
        });
    }

    if let Some(configured) = state.ui.media_player_path() {
        let player = std::path::PathBuf::from(&configured);
        let meta = std::fs::symlink_metadata(&player).map_err(|_| CommandError::Validation {
            message: "Configured media player path does not exist.".to_owned(),
        })?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(CommandError::Validation {
                message: "Configured media player must be a regular non-symlink file.".to_owned(),
            });
        }
        std::process::Command::new(&player)
            .arg("--")
            .arg(&media_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|_| CommandError::Internal {
                message: "Could not launch configured media player.".to_owned(),
            })?;
        return Ok(());
    }

    if preview.is_partial {
        return Err(CommandError::Validation {
            message: "Configure a media player (VLC or mpv) in Settings → Automation to preview in-progress downloads".to_owned(),
        });
    }

    tauri_plugin_opener::OpenerExt::opener(&app)
        .open_path(media_path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|_| CommandError::Internal {
            message: "Could not open media file with default player.".to_owned(),
        })
}

fn parse_power_action_dto(
    raw: &str,
) -> Result<dm_protocol::v1::SessionPowerActionDto, CommandError> {
    match raw.to_ascii_lowercase().as_str() {
        "none" => Ok(dm_protocol::v1::SessionPowerActionDto::None),
        "sleep" => Ok(dm_protocol::v1::SessionPowerActionDto::Sleep),
        "shutdown" => Ok(dm_protocol::v1::SessionPowerActionDto::Shutdown),
        _ => Err(CommandError::Validation {
            message: "Invalid power action (expected none, sleep, or shutdown).".to_owned(),
        }),
    }
}

#[tauri::command]
pub async fn set_power_action(
    state: State<'_, AppState>,
    args: PowerActionArgs,
) -> Result<dm_protocol::v1::PowerActionResponse, CommandError> {
    let action = parse_power_action_dto(&args.action)?;
    if action == dm_protocol::v1::SessionPowerActionDto::None
        && let Ok(mut g) = state.armed_power_countdown.lock()
    {
        *g = None;
    }
    let req = dm_protocol::v1::PowerActionRequest { action };
    with_client(&state.supervisor, move |c| async move {
        c.set_power_action(&req).await
    })
    .await
}

#[tauri::command]
pub async fn trigger_power_action_now(
    state: State<'_, AppState>,
    args: PowerActionArgs,
) -> Result<(), CommandError> {
    let action = take_armed_power_action(&state.armed_power_countdown, &args.action)?;
    tauri::async_runtime::spawn_blocking(move || dm_platform::trigger_system_power_action(action))
        .await
        .map_err(|_| CommandError::Internal {
            message: "Power action task panicked.".to_owned(),
        })?
        .map_err(|e| CommandError::Internal {
            message: e.to_string(),
        })
}

#[tauri::command]
pub fn get_clipboard_monitor(state: State<'_, AppState>) -> bool {
    state.clipboard.is_enabled()
}

#[tauri::command]
pub fn set_clipboard_monitor<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: ClipboardMonitorArgs,
) -> Result<bool, CommandError> {
    state
        .ui
        .set_clipboard_monitor(args.enabled)
        .map_err(|_| CommandError::Internal {
            message: "Could not save clipboard monitor preference.".to_owned(),
        })?;
    state.clipboard.set_enabled(&app, args.enabled);
    Ok(args.enabled)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct StartWithComputerArgs {
    pub enabled: bool,
}

#[tauri::command]
pub fn get_start_with_computer(state: State<'_, AppState>) -> StartupView {
    startup::view(state.portable.portable)
}

#[tauri::command]
pub fn set_start_with_computer(
    state: State<'_, AppState>,
    args: StartWithComputerArgs,
) -> Result<StartupView, CommandError> {
    startup::set(state.portable.portable, args.enabled)
        .map_err(|message| CommandError::Internal { message })
}

const MAX_OPENSSH_PUBKEY_BYTES: usize = 4096;
const MAX_METALINK_INPUT_BYTES: usize = 1_048_576;
const MAX_TORRENT_INPUT_BYTES: usize = 24 * 1024 * 1024;
const MAX_TORRENT_SELECTED_FILES: usize = 50_000;
const MAX_DOH_BOOTSTRAP_IPS: usize = 16;

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApproveSftpHostKeyArgs {
    pub host: String,
    pub port: Option<u16>,
    pub key_openssh: String,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnqueueMetalinkArgs {
    pub xml_or_url: String,
    pub dest_dir: Option<String>,
    pub allow_private_network: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnqueueTorrentArgs {
    pub magnet_or_torrent_b64: String,
    pub dest_dir: Option<String>,
    pub selected_files: Option<Vec<usize>>,
    pub seed_ratio: Option<f64>,
    pub allow_lan_peers: Option<bool>,
    pub allow_private_network: Option<bool>,
}

pub fn validate_network_settings(
    settings: &dm_protocol::v1::NetworkSettingsDto,
) -> Result<(), CommandError> {
    if let Some(ref ep) = settings.doh_endpoint {
        let trimmed = ep.trim();
        if !trimmed.is_empty() {
            if trimmed.len() > 2048 || trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
                return Err(CommandError::Validation {
                    message: "DoH endpoint must be <= 2048 bytes with no control characters."
                        .to_owned(),
                });
            }
            let parsed = url::Url::parse(trimmed).map_err(|_| CommandError::Validation {
                message: "DoH endpoint is not a valid URL.".to_owned(),
            })?;
            if parsed.scheme() != "https"
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(CommandError::Validation {
                    message: "DoH endpoint must use https:// without embedded credentials."
                        .to_owned(),
                });
            }
        }
    }
    if settings.doh_bootstrap_ips.len() > MAX_DOH_BOOTSTRAP_IPS {
        return Err(CommandError::Validation {
            message: "At most 16 DoH bootstrap IP addresses are allowed.".to_owned(),
        });
    }
    for raw_ip in &settings.doh_bootstrap_ips {
        let trimmed = raw_ip.trim();
        if trimmed.parse::<std::net::IpAddr>().is_err() {
            return Err(CommandError::Validation {
                message: "DoH bootstrap IP entry must be a valid IPv4 or IPv6 literal.".to_owned(),
            });
        }
    }
    if let Some(ref nic) = settings.bind_interface {
        let trimmed = nic.trim();
        if trimmed.len() > 128 || trimmed.bytes().any(|b| b <= 0x1F || b == 0x7F) {
            return Err(CommandError::Validation {
                message: "Network interface selector must be <= 128 bytes with no control chars."
                    .to_owned(),
            });
        }
    }
    Ok(())
}

pub fn validate_approve_sftp_args(
    args: ApproveSftpHostKeyArgs,
) -> Result<dm_protocol::v1::SftpApproveHostKeyRequest, CommandError> {
    let host = validate_small_string("host", &args.host)?;
    let port = args.port.unwrap_or(22);
    if port == 0 {
        return Err(CommandError::Validation {
            message: "SSH port must be between 1 and 65535.".to_owned(),
        });
    }
    let key = args.key_openssh.trim();
    if key.is_empty()
        || key.len() > MAX_OPENSSH_PUBKEY_BYTES
        || key.bytes().any(|b| b <= 0x1F || b == 0x7F)
    {
        return Err(CommandError::Validation {
            message: "OpenSSH public key must be 1..=4096 bytes with no control characters."
                .to_owned(),
        });
    }
    Ok(dm_protocol::v1::SftpApproveHostKeyRequest {
        host,
        port,
        key_openssh: key.to_owned(),
    })
}

pub fn validate_metalink_args(
    args: EnqueueMetalinkArgs,
) -> Result<dm_protocol::v1::MetalinkEnqueueRequest, CommandError> {
    let trimmed = args.xml_or_url.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_METALINK_INPUT_BYTES {
        return Err(CommandError::Validation {
            message: "Metalink XML or URL must be 1..=1048576 bytes.".to_owned(),
        });
    }
    let dest_dir = args
        .dest_dir
        .as_deref()
        .map(validate_display_path)
        .transpose()?;
    Ok(dm_protocol::v1::MetalinkEnqueueRequest {
        xml_or_url: trimmed.to_owned(),
        dest_dir,
        allow_private_network: args.allow_private_network.unwrap_or(false),
    })
}

fn validate_seed_ratio(ratio: f64) -> Result<f64, CommandError> {
    if ratio.is_finite() && ratio >= 0.0 {
        return Ok(ratio);
    }
    Err(CommandError::Validation {
        message: "Torrent seedRatio must be a finite non-negative number.".to_owned(),
    })
}

pub fn validate_torrent_args(
    args: EnqueueTorrentArgs,
) -> Result<dm_protocol::v1::TorrentEnqueueRequest, CommandError> {
    let trimmed = args.magnet_or_torrent_b64.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_TORRENT_INPUT_BYTES {
        return Err(CommandError::Validation {
            message: "Torrent payload must be non-empty and <= 24 MiB.".to_owned(),
        });
    }
    if let Some(ref files) = args.selected_files
        && files.len() > MAX_TORRENT_SELECTED_FILES
    {
        return Err(CommandError::Validation {
            message: "Torrent selectedFiles exceeds 50000-file limit.".to_owned(),
        });
    }
    let seed_ratio = validate_seed_ratio(args.seed_ratio.unwrap_or(0.0))?;
    let dest_dir = args
        .dest_dir
        .as_deref()
        .map(validate_display_path)
        .transpose()?;
    Ok(dm_protocol::v1::TorrentEnqueueRequest {
        magnet_or_torrent_b64: trimmed.to_owned(),
        dest_dir,
        selected_files: args.selected_files,
        seed_ratio,
        allow_lan_peers: args.allow_lan_peers.unwrap_or(false),
        allow_private_network: args.allow_private_network.unwrap_or(false),
    })
}

#[tauri::command]
pub async fn get_network_settings(
    state: State<'_, AppState>,
) -> Result<dm_protocol::v1::NetworkSettingsDto, CommandError> {
    with_client(&state.supervisor, |c| async move {
        c.get_network_settings().await
    })
    .await
}

#[tauri::command]
pub async fn update_network_settings(
    state: State<'_, AppState>,
    settings: dm_protocol::v1::NetworkSettingsDto,
) -> Result<dm_protocol::v1::NetworkSettingsDto, CommandError> {
    validate_network_settings(&settings)?;
    with_client(&state.supervisor, move |c| async move {
        c.update_network_settings(&settings).await
    })
    .await
}

#[tauri::command]
pub async fn list_network_interfaces(
    state: State<'_, AppState>,
) -> Result<Vec<dm_protocol::v1::NetworkInterfaceDto>, CommandError> {
    with_client(&state.supervisor, |c| async move {
        c.list_network_interfaces().await
    })
    .await
}

#[tauri::command]
pub async fn approve_sftp_host_key(
    state: State<'_, AppState>,
    args: ApproveSftpHostKeyArgs,
) -> Result<dm_protocol::v1::SftpApproveHostKeyResponse, CommandError> {
    let req = validate_approve_sftp_args(args)?;
    with_client(&state.supervisor, move |c| async move {
        c.approve_sftp_host_key(&req).await
    })
    .await
}

#[tauri::command]
pub async fn enqueue_metalink(
    state: State<'_, AppState>,
    args: EnqueueMetalinkArgs,
) -> Result<dm_protocol::v1::EnqueueResponse, CommandError> {
    let req = validate_metalink_args(args)?;
    with_client(&state.supervisor, move |c| async move {
        c.enqueue_metalink(&req).await
    })
    .await
}

#[tauri::command]
pub async fn enqueue_torrent(
    state: State<'_, AppState>,
    args: EnqueueTorrentArgs,
) -> Result<dm_protocol::v1::EnqueueResponse, CommandError> {
    let req = validate_torrent_args(args)?;
    with_client(&state.supervisor, move |c| async move {
        c.enqueue_torrent(&req).await
    })
    .await
}

// ---------------------------------------------------------------------------------------------
// Phase 7 M7.4b: saved remotes and hand-off (main window only)
// ---------------------------------------------------------------------------------------------

/// A saved remote without its key. No command returns the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDto {
    pub id: String,
    pub label: String,
    pub url: String,
    pub pin_sha256: Option<String>,
    pub created_at: i64,
}

impl From<dm_protocol::v1::SavedRemoteView> for RemoteDto {
    fn from(r: dm_protocol::v1::SavedRemoteView) -> Self {
        Self {
            id: r.id,
            label: r.label,
            url: r.url,
            pin_sha256: r.pin_sha256,
            created_at: r.created_at,
        }
    }
}

/// The key goes to the daemon, which writes it to the credential store of the system.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AddRemoteArgs {
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub pin_sha256: Option<String>,
    #[serde(with = "dm_protocol::redacted::wire_secret")]
    pub api_key: dm_protocol::Redacted<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct HandoffArgs {
    pub id: String,
    pub remote_id: String,
    /// Consent for this one hand-off. Nothing stores it.
    #[serde(default)]
    pub send_headers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffResultDto {
    pub handoff: HandoffDto,
    pub withheld_headers: Vec<String>,
}

/// Lists the saved remotes.
///
/// # Errors
/// Returns [`CommandError`] when the daemon cannot be reached.
pub async fn list_remotes_impl(sup: &Supervisor) -> Result<Vec<RemoteDto>, CommandError> {
    let list = with_client(sup, |c| async move { c.list_remotes().await }).await?;
    Ok(list.items.into_iter().map(RemoteDto::from).collect())
}

/// Saves a remote.
///
/// # Errors
/// Returns [`CommandError`] when the daemon refuses the address, the pin or the label.
pub async fn add_remote_impl(
    sup: &Supervisor,
    args: AddRemoteArgs,
) -> Result<RemoteDto, CommandError> {
    let request = dm_protocol::v1::SavedRemoteCreateRequest {
        label: args.label,
        url: args.url,
        pin_sha256: args.pin_sha256,
        api_key: args.api_key,
    };
    with_client(sup, |c| async move { c.add_remote(&request).await })
        .await
        .map(RemoteDto::from)
}

/// Deletes a saved remote and its key.
///
/// # Errors
/// Returns [`CommandError`] when the id is unknown.
pub async fn delete_remote_impl(sup: &Supervisor, args: IdArgs) -> Result<(), CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    with_client(sup, |c| async move { c.delete_remote(&id).await }).await
}

/// Hands a download off to a saved remote.
///
/// # Errors
/// Returns [`CommandError`] when the remote does not accept it. The download is unchanged then.
pub async fn handoff_impl(
    sup: &Supervisor,
    args: HandoffArgs,
) -> Result<HandoffResultDto, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let request = dm_protocol::v1::HandoffRequest {
        remote_id: validate_download_id(&args.remote_id)?.to_owned(),
        send_headers: args.send_headers,
    };
    let done = with_client(sup, |c| async move { c.handoff(&id, &request).await }).await?;
    Ok(HandoffResultDto {
        handoff: done.handoff.into(),
        withheld_headers: done.withheld_headers,
    })
}

#[tauri::command]
pub async fn list_remotes(state: State<'_, AppState>) -> Result<Vec<RemoteDto>, CommandError> {
    list_remotes_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn add_remote(
    state: State<'_, AppState>,
    args: AddRemoteArgs,
) -> Result<RemoteDto, CommandError> {
    add_remote_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn delete_remote(state: State<'_, AppState>, args: IdArgs) -> Result<(), CommandError> {
    delete_remote_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn handoff_download(
    state: State<'_, AppState>,
    args: HandoffArgs,
) -> Result<HandoffResultDto, CommandError> {
    handoff_impl(&state.supervisor, args).await
}

// ---------------------------------------------------------------------------------------------
// Phase 7 M7.5: signatures, approved keys and receipts (main window only)
// ---------------------------------------------------------------------------------------------

/// Result of a minisign check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureDto {
    pub status: SignatureStatus,
    pub key_id: Option<String>,
    pub key_name: Option<String>,
    pub trusted_comment: Option<String>,
}

impl From<dm_protocol::v1::SignatureView> for SignatureDto {
    fn from(s: dm_protocol::v1::SignatureView) -> Self {
        Self {
            status: s.status,
            key_id: s.key_id,
            key_name: s.key_name,
            trusted_comment: s.trusted_comment,
        }
    }
}

/// A minisign key that the user approved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SigningKeyDto {
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub created_at: i64,
}

impl From<dm_protocol::v1::SigningKeyView> for SigningKeyDto {
    fn from(k: dm_protocol::v1::SigningKeyView) -> Self {
        Self {
            id: k.id,
            name: k.name,
            public_key: k.public_key,
            created_at: k.created_at,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AddSigningKeyArgs {
    pub name: String,
    pub public_key: String,
}

/// Lists the approved keys.
///
/// # Errors
/// Returns [`CommandError`] when the daemon cannot be reached.
pub async fn list_signing_keys_impl(sup: &Supervisor) -> Result<Vec<SigningKeyDto>, CommandError> {
    let list = with_client(sup, |c| async move { c.list_signing_keys().await }).await?;
    Ok(list.items.into_iter().map(SigningKeyDto::from).collect())
}

/// Approves a key.
///
/// # Errors
/// Returns [`CommandError`] when the daemon refuses the name or the key.
pub async fn add_signing_key_impl(
    sup: &Supervisor,
    args: AddSigningKeyArgs,
) -> Result<SigningKeyDto, CommandError> {
    let request = dm_protocol::v1::SigningKeyCreateRequest {
        name: args.name,
        public_key: args.public_key,
    };
    with_client(sup, |c| async move { c.add_signing_key(&request).await })
        .await
        .map(SigningKeyDto::from)
}

/// Withdraws an approval. `args.id` is a key ID of 16 hexadecimal digits.
///
/// # Errors
/// Returns [`CommandError`] when the ID is malformed or unknown.
pub async fn delete_signing_key_impl(sup: &Supervisor, args: IdArgs) -> Result<(), CommandError> {
    if args.id.len() != 16 || !args.id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CommandError::Validation {
            message: "The key ID is not valid.".to_owned(),
        });
    }
    with_client(sup, |c| async move { c.delete_signing_key(&args.id).await }).await
}

/// Writes the signed receipt of a completed download to `path`, which must not exist yet.
///
/// # Errors
/// Returns [`CommandError`] when there is no receipt, or when the file cannot be created.
pub async fn export_receipt_impl(
    sup: &Supervisor,
    id: &str,
    path: &std::path::Path,
) -> Result<(), CommandError> {
    use std::io::Write as _;

    let id = validate_download_id(id)?.to_owned();
    let receipt = with_client(sup, |c| async move { c.download_receipt(&id).await }).await?;
    let failed = || CommandError::Internal {
        message: "The receipt could not be written.".to_owned(),
    };
    let mut text = serde_json::to_string_pretty(&receipt).map_err(|_| failed())?;
    text.push('\n');
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => CommandError::Validation {
                message: "A file with this name already exists. It was not changed.".to_owned(),
            },
            _ => failed(),
        })?;
    if file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .is_err()
    {
        drop(file);
        // This call created the file, and half a receipt is of no use.
        let _ = std::fs::remove_file(path);
        return Err(failed());
    }
    Ok(())
}

#[tauri::command]
pub async fn list_signing_keys(
    state: State<'_, AppState>,
) -> Result<Vec<SigningKeyDto>, CommandError> {
    list_signing_keys_impl(&state.supervisor).await
}

#[tauri::command]
pub async fn add_signing_key(
    state: State<'_, AppState>,
    args: AddSigningKeyArgs,
) -> Result<SigningKeyDto, CommandError> {
    add_signing_key_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn delete_signing_key(
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<(), CommandError> {
    delete_signing_key_impl(&state.supervisor, args).await
}

/// Asks for a file name **from Rust** and writes the receipt there. The web view sends no path.
/// Returns whether a receipt was written; `false` means that the user closed the dialog.
#[tauri::command]
pub async fn export_receipt<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: IdArgs,
) -> Result<bool, CommandError> {
    let id = validate_download_id(&args.id)?.to_owned();
    let wanted = id.clone();
    let detail = with_client(&state.supervisor, |c| async move {
        c.get_download(&wanted).await
    })
    .await?;
    let name = format!("{}.downdeck-receipt.json", detail.summary.filename);
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog().file().set_file_name(name).blocking_save_file()
    })
    .await
    .map_err(|_| CommandError::Internal {
        message: "The file picker could not be opened.".to_owned(),
    })?;
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(false);
    };
    export_receipt_impl(&state.supervisor, &id, &path).await?;
    Ok(true)
}

// ---------------------------------------------------------------------------------------------
// Phase 8 M8.2: files chosen in Rust, streams, receipt check and versions (main window only).
//
// No argument below holds a path. Rust opens every file picker itself, and a folder is named by
// its place among the folders that Rust itself gave to the web view.
// ---------------------------------------------------------------------------------------------

/// Largest `.torrent` file: its Base64 text stays within [`MAX_TORRENT_INPUT_BYTES`].
const MAX_TORRENT_FILE_BYTES: usize = 18 * 1024 * 1024;
/// Largest report of `downdeck-daemon verify-receipt`: a receipt has 64 KiB at most.
const MAX_REPORT_BYTES: usize = 128 * 1024;
/// Time for a receipt check, without the time to read the downloaded file.
const RECEIPT_CHECK_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// A folder that Rust showed to the web view earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderChoice {
    /// The last answer of `pick_directory`.
    Picked,
    /// An entry of the last answer of `get_recent_folders`.
    Recent(usize),
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EnqueueFileArgs {
    /// Absent: the default folder.
    pub folder: Option<FolderChoice>,
}

/// The new download, or `cancelled` when the user closed the file picker.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnqueueFileResult {
    pub cancelled: bool,
    pub added: Option<AddUrlResult>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct InspectStreamArgs {
    pub url: String,
    #[serde(default)]
    pub headers: Vec<HeaderDto>,
    pub allow_private_network: Option<bool>,
    /// The address is a page with a video, which `yt-dlp` reads.
    #[serde(default)]
    pub page: bool,
}

/// What `yt-dlp` loads from a page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PageVideoArgs {
    /// `format` of a variant from `inspect_stream`; absent: the best one.
    pub format: Option<String>,
    pub title: Option<String>,
    /// Every video of the list that the address names.
    #[serde(default)]
    pub all: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct EnqueueStreamArgs {
    pub url: String,
    #[serde(default)]
    pub headers: Vec<HeaderDto>,
    /// `id` of a variant from `inspect_stream`; absent: the best one.
    pub variant_id: Option<u32>,
    /// `id` of an audio track from `inspect_stream`; absent: the default one.
    pub audio_id: Option<u32>,
    pub folder: Option<FolderChoice>,
    pub filename: Option<String>,
    pub start_paused: Option<bool>,
    pub allow_private_network: Option<bool>,
    /// The address is a page with a video, which `yt-dlp` reads.
    pub page: Option<PageVideoArgs>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamVariantView {
    pub id: u32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bandwidth: Option<u64>,
    pub codecs: Option<String>,
    pub supported: bool,
    /// The rest is there for the video of a page only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamAudioView {
    pub id: u32,
    pub name: String,
    pub language: Option<String>,
    pub default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamInspectView {
    pub supported: bool,
    pub reason: Option<String>,
    pub drm_protected: bool,
    pub kind: Option<dm_protocol::v1::StreamKind>,
    pub variants: Vec<StreamVariantView>,
    pub audio: Vec<StreamAudioView>,
    pub duration_ms: Option<u64>,
    pub estimated_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// There are better qualities that need `FFmpeg`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_ffmpeg: bool,
}

impl From<dm_protocol::v1::MediaInspectResponse> for StreamInspectView {
    fn from(found: dm_protocol::v1::MediaInspectResponse) -> Self {
        let drm_protected = found.drm_status == "drm_unsupported";
        let reason = if found.is_live {
            Some("This video is live. Try again when it is over.")
        } else if found.variants.is_empty() {
            Some("There is no video on this page.")
        } else {
            None
        };
        Self {
            supported: !drm_protected && reason.is_none(),
            reason: reason.map(str::to_owned),
            drm_protected,
            variants: found
                .variants
                .into_iter()
                .zip(0..)
                .map(|(v, id)| StreamVariantView {
                    id,
                    supported: true,
                    label: [v.label.or(v.resolution), v.ext]
                        .into_iter()
                        .flatten()
                        .map(|text| display_text(&text))
                        .reduce(|label, ext| format!("{label} · {ext}")),
                    format: v.format_selector,
                    bytes: v.estimated_bytes,
                    ..StreamVariantView::default()
                })
                .collect(),
            duration_ms: found.duration_ms,
            title: found.title.as_deref().map(display_text),
            needs_ffmpeg: found.needs_ffmpeg,
            ..Self::default()
        }
    }
}

impl From<dm_protocol::v1::StreamInspectResponse> for StreamInspectView {
    fn from(found: dm_protocol::v1::StreamInspectResponse) -> Self {
        Self {
            supported: found.supported,
            reason: found.reason.as_deref().map(display_text),
            drm_protected: found.drm_protected,
            kind: found.kind,
            variants: found
                .variants
                .into_iter()
                .map(|v| StreamVariantView {
                    id: v.id,
                    width: v.width,
                    height: v.height,
                    bandwidth: v.bandwidth,
                    codecs: v.codecs.as_deref().map(display_text),
                    supported: v.supported,
                    ..StreamVariantView::default()
                })
                .collect(),
            audio: found
                .audio
                .into_iter()
                .map(|a| StreamAudioView {
                    id: a.id,
                    name: display_text(&a.name),
                    language: a.language.as_deref().map(display_text),
                    default: a.default,
                })
                .collect(),
            duration_ms: found.duration_ms,
            estimated_bytes: found.estimated_bytes,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct VerifyReceiptArgs {
    /// Ask for the downloaded file too, and compare it with the receipt.
    pub check_file: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptProblemDto {
    pub code: String,
    pub message: String,
}

/// The signed facts of a receipt, ready to be shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptContentsDto {
    pub filename: String,
    pub source_url: String,
    pub total_bytes: u64,
    pub blake3: String,
    pub sha256: Option<String>,
    pub issued_at: i64,
    pub completed_at: Option<i64>,
    pub signature_status: SignatureStatus,
}

/// `valid` means: unchanged, signed by this installation, and the file, if chosen, matches.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptCheckView {
    pub cancelled: bool,
    pub valid: bool,
    pub problem: Option<ReceiptProblemDto>,
    pub signer_fingerprint: Option<String>,
    pub file_matches: Option<bool>,
    pub contents: Option<ReceiptContentsDto>,
}

/// What `downdeck-daemon verify-receipt --json` prints.
#[derive(Debug, Deserialize)]
struct ReceiptReport {
    ok: bool,
    error: Option<ReceiptProblemDto>,
    signer_fingerprint: Option<String>,
    file_matches: Option<bool>,
    contents: Option<dm_protocol::receipt::Receipt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfoView {
    pub desktop_version: &'static str,
    /// `None` while no daemon answers.
    pub daemon_version: Option<String>,
    pub os: &'static str,
    pub arch: &'static str,
    pub portable: bool,
}

/// Text from a file or a server: no control characters, no characters that turn the reading
/// direction, and a bounded length.
fn display_text(raw: &str) -> String {
    raw.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(2048)
        .collect()
}

/// Reads a chosen file of at most `max` bytes with one of the given endings.
fn read_chosen(
    path: &std::path::Path,
    endings: &[&str],
    max: usize,
) -> Result<Vec<u8>, CommandError> {
    use std::io::Read as _;

    let refused = |message: String| CommandError::Validation { message };
    let known = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| endings.iter().any(|known| e.eq_ignore_ascii_case(known)));
    if !known {
        return Err(refused(format!(
            "Choose a file that ends in .{}.",
            endings.join(" or .")
        )));
    }
    let unreadable = |_| refused("The file could not be read.".to_owned());
    // Before the open, which would wait on a pipe.
    if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
        return Err(refused("The choice is not a file.".to_owned()));
    }
    let mut content = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut content))
        .map_err(unreadable)?;
    if content.len() > max {
        return Err(refused(format!(
            "The file is larger than {} MiB.",
            max / (1024 * 1024)
        )));
    }
    Ok(content)
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CommandError> + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| CommandError::Internal {
            message: "The file could not be processed.".to_owned(),
        })?
}

/// Opens the file picker in this process. `None` means that the user closed it.
async fn pick_existing<R: Runtime>(
    app: &AppHandle<R>,
    title: &'static str,
    filter: Option<(&'static str, &'static [&'static str])>,
) -> Result<Option<std::path::PathBuf>, CommandError> {
    let app = app.clone();
    blocking(move || {
        let mut dialog = app.dialog().file().set_title(title);
        if let Some((name, endings)) = filter {
            dialog = dialog.add_filter(name, endings);
        }
        Ok(dialog.blocking_pick_file().and_then(|p| p.into_path().ok()))
    })
    .await
}

fn folder_path(
    state: &AppState,
    choice: Option<FolderChoice>,
) -> Result<Option<String>, CommandError> {
    choice
        .map(|choice| {
            let folder = state
                .offered_folder(choice)
                .ok_or_else(|| CommandError::Validation {
                    message: "This folder is no longer offered. Choose it again.".to_owned(),
                })?;
            validate_display_path(&folder).map_err(CommandError::from)
        })
        .transpose()
}

pub async fn app_info_impl(sup: &Supervisor, portable: bool) -> AppInfoView {
    AppInfoView {
        desktop_version: env!("CARGO_PKG_VERSION"),
        daemon_version: health_impl(sup).await.ok().map(|h| h.daemon_version),
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        portable,
    }
}

pub async fn enqueue_torrent_file_impl(
    sup: &Supervisor,
    path: std::path::PathBuf,
    dest_dir: Option<String>,
) -> Result<AddUrlResult, CommandError> {
    let text = blocking(move || {
        read_chosen(&path, &["torrent"], MAX_TORRENT_FILE_BYTES)
            .map(|raw| dm_protocol::base64::encode(&raw))
    })
    .await?;
    let request = validate_torrent_args(EnqueueTorrentArgs {
        magnet_or_torrent_b64: text,
        dest_dir,
        selected_files: None,
        seed_ratio: None,
        allow_lan_peers: None,
        allow_private_network: None,
    })?;
    with_client(sup, |c| async move { c.enqueue_torrent(&request).await })
        .await
        .map(AddUrlResult::from)
}

pub async fn enqueue_metalink_file_impl(
    sup: &Supervisor,
    path: std::path::PathBuf,
    dest_dir: Option<String>,
) -> Result<AddUrlResult, CommandError> {
    let xml = blocking(move || {
        let raw = read_chosen(&path, &["metalink", "meta4"], MAX_METALINK_INPUT_BYTES)?;
        String::from_utf8(raw).map_err(|_| CommandError::Validation {
            message: "The file is not a Metalink document.".to_owned(),
        })
    })
    .await?;
    // The daemon takes a document or an address in one field. A file never stands for an address.
    if !xml
        .trim_start_matches('\u{feff}')
        .trim_start()
        .starts_with('<')
    {
        return Err(CommandError::Validation {
            message: "The file is not a Metalink document.".to_owned(),
        });
    }
    let request = validate_metalink_args(EnqueueMetalinkArgs {
        xml_or_url: xml.trim_start_matches('\u{feff}').to_owned(),
        dest_dir,
        allow_private_network: None,
    })?;
    with_client(sup, |c| async move { c.enqueue_metalink(&request).await })
        .await
        .map(AddUrlResult::from)
}

pub async fn inspect_stream_impl(
    sup: &Supervisor,
    args: InspectStreamArgs,
) -> Result<StreamInspectView, CommandError> {
    let url = validate_url(&args.url)?;
    let headers = request_headers(args.headers)?;
    let allow_private_network = args.allow_private_network.unwrap_or(false);
    if args.page {
        let request = dm_protocol::v1::MediaInspectRequest {
            url,
            referrer_url: None,
            headers,
            allow_private_network,
        };
        return with_client(sup, |c| async move { c.inspect_media(&request).await })
            .await
            .map(StreamInspectView::from);
    }
    let request = dm_protocol::v1::StreamInspectRequest {
        url,
        headers,
        allow_private_network,
        ..Default::default()
    };
    with_client(sup, |c| async move { c.inspect_stream(&request).await })
        .await
        .map(StreamInspectView::from)
}

pub async fn enqueue_stream_impl(
    sup: &Supervisor,
    args: EnqueueStreamArgs,
    dest_dir: Option<String>,
) -> Result<AddUrlResult, CommandError> {
    let url = validate_url(&args.url)?;
    if let Some(video) = args.page {
        let request = dm_protocol::v1::MediaEnqueueRequest {
            url,
            dest_dir,
            filename: None,
            format_selector: video.format,
            allow_playlist: video.all,
            embed_subtitles: false,
            embed_chapters: false,
            embed_thumbnail: false,
            allow_private_network: args.allow_private_network.unwrap_or(false),
            source_title: video.title.as_deref().map(display_text),
            tags: Vec::new(),
            start_paused: args.start_paused.unwrap_or(false),
        };
        return with_client(sup, |c| async move { c.enqueue_media(&request).await })
            .await
            .map(AddUrlResult::from);
    }
    let request = dm_protocol::v1::StreamEnqueueRequest {
        url,
        headers: request_headers(args.headers)?,
        variant_id: args.variant_id,
        audio_id: args.audio_id,
        dest_dir,
        filename: args
            .filename
            .as_deref()
            .map(validate_filename)
            .transpose()?,
        start_paused: args.start_paused.unwrap_or(false),
        allow_private_network: args.allow_private_network.unwrap_or(false),
        ..Default::default()
    };
    with_client(sup, |c| async move { c.enqueue_stream(&request).await })
        .await
        .map(AddUrlResult::from)
}

/// Runs a program without input and without this process's environment. `None` means that it could
/// not start or did not end in time; it is stopped then. Blocking.
fn run_bounded(
    mut command: std::process::Command,
    limit: std::time::Duration,
) -> Option<(bool, Vec<u8>)> {
    use std::io::Read as _;
    use std::process::Stdio;

    command
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
        // Windows cannot load its own system libraries without it.
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    // Closing the pipe after the limit makes a program that writes more fail.
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let read = stdout
            .take(MAX_REPORT_BYTES as u64 + 1)
            .read_to_end(&mut text);
        read.ok().filter(|n| *n <= MAX_REPORT_BYTES).map(|_| text)
    });
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some((status.success(), reader.join().ok()??))
}

/// Reads the report of the daemon program. Its `ok` and its exit code must agree.
fn receipt_view(success: bool, report: &[u8]) -> Option<ReceiptCheckView> {
    let report: ReceiptReport = serde_json::from_slice(report).ok()?;
    if report.ok != success || report.ok == report.error.is_some() {
        return None;
    }
    // What an invalid receipt claims is not shown, so the web view does not get it.
    let contents = report.contents.filter(|_| report.ok);
    Some(ReceiptCheckView {
        cancelled: false,
        valid: report.ok,
        problem: report.error.map(|e| ReceiptProblemDto {
            code: display_text(&e.code),
            message: display_text(&e.message),
        }),
        signer_fingerprint: report.signer_fingerprint.as_deref().map(display_text),
        file_matches: report.file_matches,
        contents: contents.map(|r| ReceiptContentsDto {
            filename: display_text(&r.filename),
            source_url: display_text(&r.source_url),
            total_bytes: r.total_bytes,
            blake3: display_text(&r.blake3),
            sha256: r.sha256.as_deref().map(display_text),
            issued_at: r.issued_at,
            completed_at: r.completed_at,
            signature_status: r.signature_status,
        }),
    })
}

/// Checks a receipt with the bundled daemon program, because the shell links no cryptography. The
/// program only reads the two files; it starts no daemon. Blocking.
fn check_receipt(
    program: &std::path::Path,
    receipt: &std::path::Path,
    file: Option<&std::path::Path>,
    own_key: Option<[u8; 32]>,
) -> Result<ReceiptCheckView, CommandError> {
    let mut command = std::process::Command::new(program);
    command.args(["verify-receipt", "--json"]);
    let mut limit = RECEIPT_CHECK_LIMIT;
    if let Some(file) = file {
        let mut option = std::ffi::OsString::from("--file=");
        option.push(file);
        command.arg(option);
        // At least 10 MiB/s, and an hour at most.
        let size = std::fs::metadata(file).map_or(0, |m| m.len());
        let reading = std::time::Duration::from_secs((size / (10 * 1024 * 1024)).min(3600));
        limit += reading;
    }
    if let Some(key) = own_key {
        command.arg(format!("--signer={}", dm_protocol::base64::encode(&key)));
    }
    command.arg("--").arg(receipt);
    run_bounded(command, limit)
        .and_then(|(success, report)| receipt_view(success, &report))
        .ok_or_else(|| CommandError::Internal {
            message: "The receipt check could not be completed.".to_owned(),
        })
}

/// Versions and platform for the About page.
#[tauri::command]
pub async fn get_app_info(state: State<'_, AppState>) -> Result<AppInfoView, CommandError> {
    Ok(app_info_impl(&state.supervisor, state.portable.portable).await)
}

/// Asks for a `.torrent` file **from Rust** and adds it. The web view sends no path.
#[tauri::command]
pub async fn enqueue_torrent_file<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: EnqueueFileArgs,
) -> Result<EnqueueFileResult, CommandError> {
    let dest_dir = folder_path(&state, args.folder)?;
    let filter = Some(("Torrent", &["torrent"][..]));
    let Some(path) = pick_existing(&app, "Choose a .torrent file", filter).await? else {
        return Ok(EnqueueFileResult::cancelled());
    };
    enqueue_torrent_file_impl(&state.supervisor, path, dest_dir)
        .await
        .map(EnqueueFileResult::added)
}

/// Asks for a Metalink file **from Rust** and adds it. The web view sends no path.
#[tauri::command]
pub async fn enqueue_metalink_file<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: EnqueueFileArgs,
) -> Result<EnqueueFileResult, CommandError> {
    let dest_dir = folder_path(&state, args.folder)?;
    let filter = Some(("Metalink", &["metalink", "meta4"][..]));
    let Some(path) = pick_existing(&app, "Choose a Metalink file", filter).await? else {
        return Ok(EnqueueFileResult::cancelled());
    };
    enqueue_metalink_file_impl(&state.supervisor, path, dest_dir)
        .await
        .map(EnqueueFileResult::added)
}

impl EnqueueFileResult {
    fn cancelled() -> Self {
        Self {
            cancelled: true,
            added: None,
        }
    }

    fn added(added: AddUrlResult) -> Self {
        Self {
            cancelled: false,
            added: Some(added),
        }
    }
}

/// Lists the qualities of an HLS or DASH stream. Nothing is added.
#[tauri::command]
pub async fn inspect_stream(
    state: State<'_, AppState>,
    args: InspectStreamArgs,
) -> Result<StreamInspectView, CommandError> {
    inspect_stream_impl(&state.supervisor, args).await
}

#[tauri::command]
pub async fn enqueue_stream(
    state: State<'_, AppState>,
    args: EnqueueStreamArgs,
) -> Result<AddUrlResult, CommandError> {
    let dest_dir = folder_path(&state, args.folder)?;
    enqueue_stream_impl(&state.supervisor, args, dest_dir).await
}

/// Asks for a receipt, and for the downloaded file if wanted, **from Rust** and checks them. The
/// web view sends no path.
#[tauri::command]
pub async fn verify_receipt_file<R: Runtime>(
    app: AppHandle<R>,
    state: State<'_, AppState>,
    args: VerifyReceiptArgs,
) -> Result<ReceiptCheckView, CommandError> {
    let cancelled = || ReceiptCheckView {
        cancelled: true,
        ..ReceiptCheckView::default()
    };
    let filter = Some(("Receipt", &["json"][..]));
    let Some(receipt) = pick_existing(&app, "Choose a receipt", filter).await? else {
        return Ok(cancelled());
    };
    let file = if args.check_file.unwrap_or(false) {
        match pick_existing(&app, "Choose the downloaded file", None).await? {
            Some(file) => Some(file),
            None => return Ok(cancelled()),
        }
    } else {
        None
    };
    let program = crate::daemon::daemon_binary().ok_or_else(|| CommandError::Internal {
        message: "The daemon program was not found.".to_owned(),
    })?;
    let root = state.supervisor.data_root().to_path_buf();
    blocking(move || {
        let own_key = dm_protocol::receipt::installation_key(&root);
        check_receipt(&program, &receipt, file.as_deref(), own_key)
    })
    .await
}

#[cfg(test)]
mod browser_status_tests {
    use super::*;
    use dm_native_host::register::{BrowserKind, BrowserStatusRow, TargetStatus};

    #[test]
    fn a_registration_is_no_contact_and_a_shared_entry_is_named() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let host = tmp.path().join("host.exe");
        let row = |browser, key: &str| BrowserStatusRow {
            browser,
            status: TargetStatus::Installed {
                host_path: host.to_string_lossy().into_owned(),
                mode: "standard".to_owned(),
                version_ok: true,
            },
            manifest_path: Some("one file for all".to_owned()),
            registry_key: Some(key.to_owned()),
        };
        let all = [
            row(BrowserKind::Chrome, "google"),
            row(BrowserKind::Edge, "microsoft"),
            row(BrowserKind::Brave, "google"),
        ];
        let chrome = map_status_row(all[0].clone(), &all, tmp.path());
        assert_eq!(chrome.state, "installed");
        assert_eq!(chrome.last_contact_ms, None);
        assert_eq!(chrome.shared_with, ["brave"]);

        std::fs::write(tmp.path().join("last-contact-edge"), "1").expect("contact");
        let edge = map_status_row(all[1].clone(), &all, tmp.path());
        assert!(edge.last_contact_ms.is_some());
        assert_eq!(edge.shared_with, Vec::<String>::new());
    }
}

#[cfg(test)]
mod phase5_validation_tests {
    use super::*;

    #[test]
    fn phase5_args_reject_unknown_fields_and_invalid_values() {
        assert!(
            serde_json::from_str::<ApproveSftpHostKeyArgs>(
                r#"{"host":"a.org","keyOpenssh":"ssh-ed25519 AAA","extra":1}"#
            )
            .is_err()
        );
        assert!(
            serde_json::from_str::<EnqueueMetalinkArgs>(r#"{"xmlOrUrl":"<m/>","evil":true}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<EnqueueTorrentArgs>(r#"{"magnetOrTorrentB64":"abc","bogus":1}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<dm_protocol::v1::NetworkSettingsDto>(
                r#"{"dns_mode":"system","rogue":1}"#
            )
            .is_err()
        );

        // validate_vault_kind MUST NOT echo untrusted input.
        let sentinel = "EVIL_ECHO_SENTINEL_12345";
        let err = validate_vault_kind(sentinel).unwrap_err();
        let msg = serde_json::to_string(&err).unwrap();
        assert!(
            !msg.contains(sentinel),
            "must not echo raw vault kind: {msg}"
        );

        // Port 0, control chars, oversize SSH key rejected.
        assert!(
            validate_approve_sftp_args(ApproveSftpHostKeyArgs {
                host: "a.org".into(),
                port: Some(0),
                key_openssh: "ssh-ed25519 AAA".into(),
            })
            .is_err()
        );
        assert!(
            validate_approve_sftp_args(ApproveSftpHostKeyArgs {
                host: "a.org".into(),
                port: Some(22),
                key_openssh: "ssh-ed25519\nAAA".into(),
            })
            .is_err()
        );
        assert!(
            validate_approve_sftp_args(ApproveSftpHostKeyArgs {
                host: "a.org".into(),
                port: Some(22),
                key_openssh: "A".repeat(MAX_OPENSSH_PUBKEY_BYTES + 1),
            })
            .is_err()
        );

        // Oversize Metalink rejected.
        assert!(
            validate_metalink_args(EnqueueMetalinkArgs {
                xml_or_url: "x".repeat(MAX_METALINK_INPUT_BYTES + 1),
                dest_dir: None,
                allow_private_network: None,
            })
            .is_err()
        );

        // NaN, Infinity, negative seed_ratio, oversize torrent payload rejected.
        for bad_ratio in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1] {
            assert!(
                validate_torrent_args(EnqueueTorrentArgs {
                    magnet_or_torrent_b64: "d8:announce".into(),
                    dest_dir: None,
                    selected_files: None,
                    seed_ratio: Some(bad_ratio),
                    allow_lan_peers: None,
                    allow_private_network: None,
                })
                .is_err(),
                "expected err for seed_ratio={bad_ratio}"
            );
        }
        assert!(
            validate_torrent_args(EnqueueTorrentArgs {
                magnet_or_torrent_b64: "d8:announce".into(),
                dest_dir: None,
                selected_files: Some(vec![0; MAX_TORRENT_SELECTED_FILES + 1]),
                seed_ratio: Some(0.0),
                allow_lan_peers: None,
                allow_private_network: None,
            })
            .is_err()
        );

        // Invalid DoH endpoint (plaintext http://) and >16 bootstrap IPs rejected.
        assert!(
            validate_network_settings(&dm_protocol::v1::NetworkSettingsDto {
                doh_endpoint: Some("http://dns.example/dns-query".into()),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            validate_network_settings(&dm_protocol::v1::NetworkSettingsDto {
                doh_bootstrap_ips: vec!["1.1.1.1".into(); MAX_DOH_BOOTSTRAP_IPS + 1],
                ..Default::default()
            })
            .is_err()
        );
    }
}

#[cfg(test)]
mod phase8_receipt_and_file_tests {
    use super::*;
    use std::process::Command;
    use std::time::Duration;

    #[test]
    fn a_report_needs_an_exit_code_that_agrees_with_it() {
        let valid = br#"{"ok":true,"receipt":"unchanged","signer":"named","signer_fingerprint":"ab","file_matches":true}"#;
        let view = receipt_view(true, valid).expect("view");
        assert!(view.valid && view.problem.is_none());
        assert_eq!(view.file_matches, Some(true));
        assert!(receipt_view(false, valid).is_none());

        // Only a valid receipt shows what it says.
        let contents = r#""contents":{"schema":"s","app_version":"1","issued_at":1,"filename":"a.iso","total_bytes":1,"blake3":"ab","signature_status":"none","source_url":"https://a.test/","signer_pubkey_b64":"","ed25519_signature_b64":""}"#;
        let ok = format!(r#"{{"ok":true,{contents}}}"#);
        let shown = receipt_view(true, ok.as_bytes()).expect("view").contents;
        assert_eq!(shown.expect("contents").filename, "a.iso");
        let edited = format!(r#"{{"ok":false,"error":{{"code":"a","message":"b"}},{contents}}}"#);
        let view = receipt_view(false, edited.as_bytes()).expect("view");
        assert!(view.problem.is_some() && view.contents.is_none());

        let refused =
            br#"{"ok":false,"error":{"code":"unknown_signer","message":"a\u202eb\u0007c"}}"#;
        let view = receipt_view(false, refused).expect("view");
        assert!(!view.valid);
        assert_eq!(view.problem.expect("problem").message, "abc");
        assert!(receipt_view(true, refused).is_none());
        for broken in [
            &b""[..],
            b"{}",
            br#"{"ok":false}"#,
            br#"{"ok":true,"error":{"code":"a","message":"b"}}"#,
        ] {
            assert!(receipt_view(false, broken).is_none());
            assert!(receipt_view(true, broken).is_none());
        }
    }

    /// Not a test of its own: the child process of the two tests below.
    #[test]
    #[ignore = "started by the other tests of this module"]
    fn child() {
        assert!(
            std::env::var_os("PATH").is_none(),
            "the environment is not cleared"
        );
        if std::env::args().any(|a| a == "slow") {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    fn child_command(extra: Option<&str>) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("exe"));
        command.args([
            "--ignored",
            "--exact",
            "commands::phase8_receipt_and_file_tests::child",
        ]);
        command.args(extra);
        command
    }

    #[test]
    fn the_program_gets_no_environment_and_is_stopped_in_time() {
        let (success, text) =
            run_bounded(child_command(None), Duration::from_secs(30)).expect("ended");
        assert!(success, "{}", String::from_utf8_lossy(&text));
        assert!(String::from_utf8_lossy(&text).contains("1 passed"));

        let started = std::time::Instant::now();
        assert!(run_bounded(child_command(Some("slow")), Duration::from_millis(300)).is_none());
        assert!(started.elapsed() < Duration::from_secs(20));
        assert!(
            run_bounded(Command::new("no-such-program-here"), Duration::from_secs(1)).is_none()
        );
    }

    #[test]
    fn a_chosen_file_is_bounded_and_has_the_right_ending() {
        let dir = tempfile::tempdir().expect("dir");
        let at = |name: &str, content: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, content).expect("write");
            path
        };
        let read = |path: &std::path::Path| read_chosen(path, &["torrent"], 4);
        assert_eq!(read(&at("a.TORRENT", b"1234")).expect("read"), b"1234");
        for refused in [
            at("b.torrent", b"12345"),
            at("c.txt", b"1"),
            at("torrent", b"1"),
            dir.path().join("missing.torrent"),
            dir.path().to_path_buf(),
        ] {
            let error = read(&refused).expect_err("refused");
            let text = serde_json::to_string(&error).expect("json");
            assert!(!text.contains(&*dir.path().to_string_lossy()), "{text}");
        }
        let folder = dir.path().join("d.torrent");
        std::fs::create_dir(&folder).expect("folder");
        assert!(read(&folder).is_err());
        // The Base64 text of the largest file still passes the check of the request.
        assert!(MAX_TORRENT_FILE_BYTES.div_ceil(3) * 4 <= MAX_TORRENT_INPUT_BYTES);
    }

    #[test]
    fn a_checksum_needs_the_length_of_its_algorithm() {
        let spec = |algo, digits: usize| {
            checksum_spec(ExpectedChecksumDto {
                algo,
                hex: "A".repeat(digits),
            })
        };
        for (algo, digits) in [
            (ChecksumAlgo::Md5, 32),
            (ChecksumAlgo::Sha256, 64),
            (ChecksumAlgo::Blake3, 64),
            (ChecksumAlgo::Sha512, 128),
        ] {
            assert_eq!(spec(algo, digits).expect("ok").hex, "a".repeat(digits));
            assert!(spec(algo, digits - 1).is_err());
            assert!(spec(algo, 0).is_err());
        }
        let odd = ExpectedChecksumDto {
            algo: ChecksumAlgo::Md5,
            hex: "g".repeat(32),
        };
        assert!(checksum_spec(odd).is_err());
    }
}

#[cfg(test)]
mod release_page_tests {
    use super::release_page;

    #[test]
    fn only_a_version_becomes_part_of_the_address() {
        let page = "https://github.com/MFayizE/downdeck/releases/tag/v0.2.0";
        assert_eq!(release_page("0.2.0").expect("a version"), page);
        for bad in [
            "",
            "0.2",
            "0.2.0/../../other",
            "0.2.0?x=1",
            "0.2.0#x",
            "latest",
        ] {
            assert!(release_page(bad).is_err(), "{bad}");
        }
    }
}

#[cfg(test)]
mod program_tests {
    use super::question_for_program;
    use dm_protocol::v1::PostProcSettingsDto;

    #[test]
    fn only_a_program_that_did_not_run_before_is_asked_about() {
        let now = PostProcSettingsDto::default();
        let mut hook = now.clone();
        hook.hook.executable = "C:/tools/sort.exe".to_owned();
        hook.hook.args_template = vec!["{file}".to_owned()];
        assert_eq!(question_for_program(&now, &hook), None, "it is off");
        hook.hook.enabled = true;
        let question = question_for_program(&now, &hook).expect("a new program");
        assert!(question.contains("C:/tools/sort.exe\n    {file}"));
        assert_eq!(question_for_program(&hook, &hook), None);
        assert_eq!(question_for_program(&hook, &now), None, "switched off");
        let mut other = hook.clone();
        other.hook.args_template.push("--delete".to_owned());
        assert!(question_for_program(&hook, &other).is_some());

        let mut scanner = now.clone();
        scanner.av.enabled = true;
        assert_eq!(question_for_program(&now, &scanner), None, "the usual one");
        scanner.av.executable = Some("C:/tools/scan.exe".to_owned());
        assert!(question_for_program(&now, &scanner).is_some());
        assert_eq!(question_for_program(&scanner, &scanner), None);
    }
}
