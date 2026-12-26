use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::ErrorCode;
use crate::redacted::{Redacted, wire_secret_map, wire_secret_opt};

/// Lifecycle state of a download item (see `04_CORE_ENGINE_DESIGN.md` §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DownloadState {
    Queued,
    Probing,
    Running,
    Paused,
    AwaitingRefresh,
    Verifying,
    Finalizing,
    Completed,
    Failed,
    Cancelled,
}

/// Range scheduling priority class (see `04_CORE_ENGINE_DESIGN.md` §2.5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PriorityMode {
    #[default]
    NormalSegmented,
    Sequential,
    HeadTailPreview,
}

/// Presence state of a finalized file on disk inside permanent history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilePresence {
    #[default]
    NotFinalized,
    Present,
    Relocated,
    Missing,
}

/// Supported integrity digest algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChecksumAlgo {
    Blake3,
    Sha256,
    Sha512,
    Md5,
}

/// Expected checksum supplied by caller or verification request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChecksumSpec {
    pub algo: ChecksumAlgo,
    pub hex: String,
}

/// HTTP/3 negotiation posture for `dm-net`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Http3Mode {
    Disabled,
    #[default]
    Auto,
    Prefer,
}

/// Negotiated transport protocol reported in live telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolKind {
    H1,
    H2,
    H3,
    #[default]
    Unknown,
}

/// Segment lifecycle state persisted in SQLite `segments`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SegmentState {
    Pending,
    Active,
    Done,
}

/// Proxy scheme supported in Phase 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyScheme {
    Http,
    Https,
    Socks5,
    Socks5h,
}

/// Per-download or per-host proxy configuration.
///
/// Passwords are wrapped in [`Redacted`] so they never appear in logs or
/// `Debug`/`Display` output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxySpec {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "wire_secret_opt"
    )]
    pub password: Option<Redacted<String>>,
}

/// Request payload for `POST /v1/downloads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnqueueRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "wire_secret_map"
    )]
    pub headers: BTreeMap<String, Redacted<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default)]
    pub priority_mode: PriorityMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_checksum: Option<ChecksumSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxySpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_conns: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bps: Option<u64>,
    #[serde(default)]
    pub allow_private_network: bool,
    #[serde(default)]
    pub start_paused: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The only hosts this download may contact, redirects included. `None` allows every host.
    /// Daemons before `M7.4a` ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_hosts: Option<Vec<String>>,
    /// Makes a repeated request safe: a second request with the same key and URL returns the
    /// download that the first one created, even after a restart. The same key with another URL is
    /// a conflict. 1 to 128 visible ASCII characters, `http` and `https` URLs only.
    /// Daemons before `M7.4b` ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
    #[serde(flatten, default)]
    pub scheme: SchemeOptions,
}

/// What only addresses of one kind need.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemeOptions {
    /// `ftp://` without encryption, when the server has none: name, password and file can be read
    /// on the way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_plaintext_ftp: bool,
    /// HTTPS address of a server that speaks S3, when it is not the one of Amazon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_endpoint: Option<String>,
    /// `us-east-1` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s3_region: Option<String>,
}

/// Warning emitted on `POST /v1/downloads` when an existing history entry has
/// the same `original_url` or completed `computed_blake3`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DedupWarning {
    pub existing_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_path: Option<String>,
    pub match_kind: String,
}

/// Response payload for `POST /v1/downloads` (`201 Created`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnqueueResponse {
    pub id: String,
    pub state: DownloadState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_warning: Option<DedupWarning>,
}

/// Compact download summary returned in list and search views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSummary {
    pub id: String,
    pub state: DownloadState,
    pub original_url: String,
    pub filename: String,
    pub dest_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    pub downloaded_bytes: u64,
    pub category: String,
    pub priority_mode: PriorityMode,
    pub file_presence: FilePresence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed_blake3: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ErrorCode>,
    /// Why it failed or waits, in a sentence for the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    /// Why the daemon paused it; absent after a manual pause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<PauseReason>,
    /// The id of its named queue; absent in the main queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<String>,
    /// Its place in the waiting line, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_place: Option<u32>,
    /// Its own speed limit in bytes per second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bps: Option<u64>,
    /// Whether it is extracted when it is complete, if the user chose that for this download. A
    /// complete one with `true` waits for its password.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extract: Option<bool>,
    /// Only for torrents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torrent: Option<TorrentStatus>,
}

/// What a torrent does beside loading its bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentStatus {
    pub activity: TorrentActivity,
    /// Peers with an open connection.
    pub connected: u32,
    /// What others got from this computer, over all runs.
    pub uploaded_bytes: u64,
    /// The sharing ends at this many uploaded bytes. `0`: nothing is shared.
    pub share_goal_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TorrentActivity {
    /// It is stopped, waits, or is complete and not shared.
    #[default]
    Idle,
    LookingForPeers,
    /// The name, the size and the files behind a magnet link are not known yet.
    FetchingDetails,
    Downloading,
    /// Complete, and others can load it from here.
    Sharing,
}

/// A pause the daemon decided on and ends by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    /// `pause_on_metered`: resumed when the connection is no longer metered.
    Metered,
}

/// Per-segment progress view returned inside [`DownloadDetail`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentView {
    pub segment_id: u32,
    pub start_offset: u64,
    pub end_offset: u64,
    pub verified_cursor: u64,
    pub state: SegmentState,
    pub speed_bps: u64,
}

/// Detailed download record returned by `GET /v1/downloads/{id}`.
///
/// Intentionally omits any ephemeral authentication headers or secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadDetail {
    pub summary: DownloadSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    pub accept_ranges: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_checksum: Option<ChecksumSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computed_sha256: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    /// Negotiated HTTP transport protocol (G5, additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<ProtocolKind>,
    /// OS Mark-of-the-Web mechanism applied on finalization, if any (G5, additive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motw_mechanism: Option<String>,
    /// The saved remote that accepted this download. Local callers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<HandoffView>,
    /// Result of the actions after the download: `running`, `ok`, `completed_with_warnings`,
    /// `blocked` or `interrupted`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postproc_status: Option<String>,
    /// What a user should know about that result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postproc_message: Option<String>,
    /// Result of the minisign check, if there was a signature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureView>,
    /// Names of the request headers this download uses, never their values. Local callers only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub request_header_names: Vec<String>,
    pub segments: Vec<SegmentView>,
}

/// Which downloads `GET /v1/downloads` lists. The default lists all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// In one of these states; empty means in any state.
    pub states: Vec<DownloadState>,
    pub category: Option<String>,
    /// At least this large. A download of unknown size does not match.
    pub min_bytes: Option<u64>,
    /// Added at this time or later (Unix epoch milliseconds, like `created_at`).
    pub created_after_ms: Option<i64>,
}

/// Paginated response for `GET /v1/downloads`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListDownloadsResponse {
    pub items: Vec<DownloadSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Request payload for `POST /v1/downloads/{id}/resume`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ResumeRequest {
    /// Throws away what is there. A complete or cancelled download starts again as a new one: a
    /// complete file stays, and a cancelled row is replaced.
    #[serde(default)]
    pub restart_from_zero: bool,
    /// Moves the download to this queue first, also while it runs. `default` is the main queue.
    /// Not for `resume-all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<String>,
    /// Puts the download at this place of the waiting line. It starts at once when there is room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<LinePlace>,
    /// The speed limit of this download in bytes per second, `0` for none. Counts at once, also
    /// while it runs. A request with nothing else does not start the download.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bps: Option<u64>,
    /// Only for torrents: how many times its size is uploaded, over all runs. Shares a complete
    /// torrent until then, and `pause` ends that. A request with nothing else does not start an
    /// unfinished one, and one that runs takes it when it is complete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_ratio: Option<f64>,
}

/// A place in the waiting line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinePlace {
    First,
    Last,
    /// Right before this download.
    Before(String),
}

/// Request payload for `POST /v1/downloads/{id}/cancel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CancelRequest {
    #[serde(default = "default_true")]
    pub delete_partial: bool,
}

impl Default for CancelRequest {
    fn default() -> Self {
        Self {
            delete_partial: true,
        }
    }
}

/// Request payload for `POST /v1/downloads/{id}/refresh` (1-Click Smart Refresh).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub new_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "wire_secret_map"
    )]
    pub headers: BTreeMap<String, Redacted<String>>,
}

/// Mechanism that verified identity during Smart Refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshVerificationMethod {
    Etag,
    Block0Blake3,
    RestartFromZero,
}

/// Response payload for `POST /v1/downloads/{id}/refresh`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshResponse {
    pub id: String,
    pub verified_by: RefreshVerificationMethod,
    pub state: DownloadState,
}

/// Request payload for `POST /v1/downloads/{id}/relink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelinkRequest {
    pub new_path: String,
    #[serde(default = "default_true")]
    pub verify_blake3: bool,
    /// The daemon moves the file to `new_path`; an unfinished download goes there at its end. A
    /// name that is taken gets a number. Local callers only.
    #[serde(default)]
    pub move_file: bool,
}

/// Response payload for `POST /v1/downloads/{id}/relink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelinkResponse {
    pub id: String,
    pub file_presence: FilePresence,
    pub final_path: String,
}

/// Request payload for `POST /v1/downloads/{id}/verify`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algo: Option<ChecksumAlgo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_hex: Option<String>,
    /// Also checks the minisign signature: `signature_path`, else the `.minisig` file beside the
    /// download, else the one that was found beside its address.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check_signature: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_path: Option<String>,
}

/// Response payload for `POST /v1/downloads/{id}/verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyResponse {
    pub matched: bool,
    pub algo: ChecksumAlgo,
    pub computed_hex: String,
    pub blake3_hex: String,
    /// Present when `check_signature` was requested.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<SignatureView>,
}

/// Result of a minisign check. Only `verified` may be shown as verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureStatus {
    /// No signature was found.
    None,
    /// Valid, and made with a key that the user approved.
    Verified,
    /// A signature is present, but its key is not approved.
    NotVerified,
    /// The signature is present in a format that is not supported.
    Unsupported,
    /// The file, the trusted comment or the signature was changed.
    Failed,
}

/// The minisign check of one download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignatureView {
    pub status: SignatureStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    /// Name the user gave the approved key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_name: Option<String>,
    /// Present only when `status` is `verified`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_comment: Option<String>,
}

/// `POST /v1/signing-keys`: approves a minisign public key. Local callers only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigningKeyCreateRequest {
    pub name: String,
    /// The text of a `.pub` file, or its `RW...` line.
    pub public_key: String,
}

/// An approved minisign key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningKeyView {
    /// Key ID as minisign prints it.
    pub id: String,
    pub name: String,
    pub public_key: String,
    pub created_at: i64,
}

/// `GET /v1/signing-keys`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningKeyListResponse {
    pub items: Vec<SigningKeyView>,
}

/// Response payload for `GET /v1/history/search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResponse {
    pub items: Vec<DownloadSummary>,
    pub total_estimate: u64,
    pub elapsed_ms: u64,
}

/// Active reason why effective global download bandwidth is capped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThrottleReason {
    None,
    Manual,
    Schedule,
    RttBufferbloat,
}

/// Response payload for `GET /v1/stats` (approved additive endpoint G1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadStatsResponse {
    #[serde(default)]
    pub counts_by_state: BTreeMap<String, u64>,
    #[serde(default)]
    pub counts_by_category: BTreeMap<String, u64>,
    #[serde(default)]
    pub global_bps: u64,
    #[serde(default)]
    pub active: u64,
    #[serde(default)]
    pub queued: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_max_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle_reason: Option<ThrottleReason>,
    /// `Unknown` counts as not metered, and is also reported while nobody needs to know.
    #[serde(default)]
    pub metered_status: MeteredStatus,
}

/// What the operating system says about the cost of the current connection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeteredStatus {
    Metered,
    Unmetered,
    #[default]
    Unknown,
}

/// The primary cause named by `GET /v1/downloads/{id}/diagnostics`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlowCause {
    UserSpeedLimit,
    ScheduleSpeedLimit,
    /// The adaptive limit lowered the speed because responses became slow.
    RttBufferbloat,
    /// Each connection is held to the same speed; more of them were proportionally faster.
    ServerPerConnCap,
    /// The server answered `429` or `503`.
    ServerThrottling,
    DiskBackpressure,
    MeteredPaused,
    Retries,
    LowPeerCount,
    NotSlow,
    /// Not enough evidence, or no cause clearly ahead of the others.
    Unknown,
}

/// What the user can do about a [`SlowCause`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SlowAction {
    ChangeSpeedLimit,
    ChangeSchedule,
    ResumeAnyway,
    WaitForServer,
    UseFasterDisk,
}

/// `GET /v1/downloads/{id}/diagnostics`: numbers measured by the transfer itself. Never a URL, a
/// header or a path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadDiagnostics {
    pub id: String,
    pub state: DownloadState,
    pub cause: SlowCause,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<SlowAction>,
    #[serde(default)]
    pub evidence: SlowEvidence,
}

/// The measurements behind a [`DownloadDiagnostics`]; absent ones were not taken.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlowEvidence {
    /// Average over the last seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_bps: Option<u64>,
    /// The daemon-wide limit now in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_bps: Option<u64>,
    /// Shares of the time the workers waited, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_wait_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_wait_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_wait_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connections: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bps_per_connection: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub best_latency_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    /// Seconds until the server is asked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_in_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peers: Option<u32>,
}

/// `GET /v1/folders/recent`: where downloads were saved last, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentFoldersResponse {
    #[serde(default)]
    pub folders: Vec<String>,
}

/// Response payload for `GET /v1/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent facts
pub struct HealthResponse {
    pub api_version: u32,
    pub daemon_version: String,
    pub pid: u32,
    pub portable: bool,
    pub uptime_ms: u64,
    pub active_downloads: u32,
    /// `true` ONLY when the remote listener runs plaintext under
    /// `--insecure-allow-plaintext-remote` (Phase 6, OQ-6.3). Omitted when `false`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub insecure: bool,
    /// `true` when this daemon enforces [`EnqueueRequest::allowed_hosts`] and honours
    /// [`EnqueueRequest::idempotency_key`]. An older daemon omits it and would ignore both, so a
    /// caller that depends on them must check this first.
    #[serde(default)]
    pub supports_allowed_hosts: bool,
    /// The program file is not the one any more that this daemon was started from: an update has
    /// replaced it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub replaced: bool,
    /// Another program may end this daemon and start it again, and nothing is lost: no running
    /// download would begin again, and it was started without options of its own. An older daemon
    /// omits it, and then nobody knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_restart: Option<bool>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(v: &bool) -> bool {
    !*v
}

/// Request payload for `POST /v1/daemon/shutdown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShutdownRequest {
    #[serde(default = "default_shutdown_timeout_ms")]
    pub timeout_ms: u64,
}

impl Default for ShutdownRequest {
    fn default() -> Self {
        Self { timeout_ms: 5_000 }
    }
}

/// Global daemon settings view returned by `GET /v1/settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)] // independent facts
pub struct SettingsView {
    pub default_dest_dir: String,
    pub max_concurrent_downloads: u8,
    pub default_max_conns_per_download: u8,
    pub write_buffer_mb: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_max_bps: Option<u64>,
    pub http3_mode: Http3Mode,
    pub overwrite_existing: bool,
    pub sqlite_synchronous_full: bool,
    /// Pause downloads while the operating system reports a metered connection.
    #[serde(default)]
    pub pause_on_metered: bool,
    /// Used for a new download that does not fit on its destination volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overflow_dir: Option<String>,
    /// The named queues. The main queue is not among them: it has the limits above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queues: Vec<DownloadQueueSpec>,
    /// Lists of links, torrent and metalink files that appear in this folder are loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_dir: Option<String>,
    /// Keep the computer from going to sleep by itself while something is loaded.
    #[serde(default = "default_true")]
    pub keep_awake: bool,
}

/// Partial update payload for `PUT /v1/settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_dest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrent_downloads: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_max_conns_per_download: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_buffer_mb: Option<u8>,
    /// `null` removes the limit; an absent field keeps it.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub global_max_bps: Option<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http3_mode: Option<Http3Mode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overwrite_existing: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sqlite_synchronous_full: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_on_metered: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_awake: Option<bool>,
    /// An existing folder with an absolute path; `null` removes it, an absent field keeps it.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub overflow_dir: Option<Option<String>>,
    /// Replaces all named queues. Downloads of a queue that is gone are in the main queue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queues: Option<Vec<DownloadQueueSpec>>,
    /// An existing folder with an absolute path, not the one for downloads; `null` removes it, an
    /// absent field keeps it. Not for remote callers.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub watch_dir: Option<Option<String>>,
}

/// Tells `null` (`Some(None)`) from an absent field (`None`, through `#[serde(default)]`).
pub fn present<'de, D, T>(value: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(value).map(Some)
}

/// Smart routing rule specification (`GET/POST /v1/rules`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingRuleSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_domain_glob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_mime_glob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_ext_glob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_url_regex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size_bytes: Option<u64>,
    pub target_dir: String,
    #[serde(default = "default_filename_template")]
    pub filename_template: String,
    pub category: String,
    #[serde(default)]
    pub priority_mode: PriorityMode,
}

/// Dry-run request payload for `POST /v1/rules/test` (G3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTestRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    /// Optional unsaved rule previewed before persisted rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_rule: Option<RoutingRuleSpec>,
}

/// Dry-run result returned by `POST /v1/rules/test` (zero DB/disk mutation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleTestResponse {
    pub matched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_name: Option<String>,
    pub resolved_dest_dir: String,
    pub resolved_filename: String,
    pub category: String,
    pub priority_mode: PriorityMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_error: Option<String>,
}

/// Speed cap policy for one local-time slot inside the 7×24 schedule curve.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ScheduleSlot {
    #[default]
    Unlimited,
    Paused,
    CapBps {
        bps: u64,
    },
}

/// Zero-telemetry adaptive RTT / bufferbloat throttling configuration.
///
/// Derives congestion strictly from active download connection RTT EWMA vs baseline;
/// sends zero background network probes when idle (`active_downloads == 0`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveThrottleConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_spike_threshold_ms")]
    pub spike_threshold_ms: u32,
    #[serde(default = "default_min_floor_bps")]
    pub min_floor_bps: u64,
    /// Opt-in OS fullscreen/meeting detector (off by default; Wayland/macOS caveats apply).
    #[serde(default)]
    pub detect_fullscreen: bool,
}

impl Default for AdaptiveThrottleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            spike_threshold_ms: default_spike_threshold_ms(),
            min_floor_bps: default_min_floor_bps(),
            detect_fullscreen: false,
        }
    }
}

/// 7×24 local-time bandwidth curve (`168` slots: `day * 24 + hour`, Mon=`0`..Sun=`6`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_schedule_slots")]
    pub slots: Vec<ScheduleSlot>,
    #[serde(default)]
    pub adaptive: AdaptiveThrottleConfig,
}

impl Default for ScheduleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            slots: default_schedule_slots(),
            adaptive: AdaptiveThrottleConfig::default(),
        }
    }
}

const fn default_spike_threshold_ms() -> u32 {
    50
}

const fn default_min_floor_bps() -> u64 {
    256 * 1024
}

fn default_schedule_slots() -> Vec<ScheduleSlot> {
    vec![ScheduleSlot::Unlimited; 7 * 24]
}

/// Compact per-segment telemetry emitted inside [`ProgressBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentProgress {
    pub id: u32,
    pub start: u64,
    pub end: u64,
    pub cursor: u64,
    pub bps: u64,
}

/// Per-download progress telemetry inside [`ProgressBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProgressItem {
    pub id: String,
    pub downloaded_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_secs: Option<u64>,
    pub active_workers: u8,
    pub protocol: ProtocolKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<SegmentProgress>,
}

/// Throttled telemetry batch pushed over `/v1/events` WebSocket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgressBatch {
    pub seq: u64,
    pub ts_ms: i64,
    pub global_bps: u64,
    pub items: Vec<DownloadProgressItem>,
}

/// Server-to-client WebSocket event union (`/v1/events`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum DownloadEvent {
    ProgressBatch(ProgressBatch),
    StateChanged {
        id: String,
        from: DownloadState,
        to: DownloadState,
        ts_ms: i64,
    },
    SmartRefreshRequired {
        download_id: String,
        original_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        referrer_url: Option<String>,
        filename: String,
    },
    MediaPreviewReady {
        id: String,
        temp_path: String,
    },
    Completed {
        id: String,
        final_path: String,
        total_bytes: u64,
        blake3_hex: String,
    },
    DownloadFailed {
        id: String,
        code: ErrorCode,
        message: String,
        retryable: bool,
    },
    /// Emitted when a Smart Routing rule classifies an enqueued/probed download (G2).
    RuleApplied {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rule_name: Option<String>,
        category: String,
        dest_dir: String,
    },
    /// The checks and actions after a download went on or are done, or work that the user asked for.
    /// The fields are those of the same name (`postproc_…`) in the download.
    ActionsChanged {
        id: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    /// Emitted when the queue drains to 0 active/queued while a session-scoped
    /// power action (`sleep` / `shutdown`) is armed (Phase 4 M4.3).
    QueueDrainedPowerAction {
        action: SessionPowerActionDto,
        countdown_secs: u64,
    },
    Lagged {
        missed: u64,
    },
}

// ============================================================================
// Phase 4 — Media Streams, Sidecars, Safe Extraction & Post-Processing DTOs
// ============================================================================

/// Pure in-memory session-scoped power action (`None | Sleep | Shutdown`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionPowerActionDto {
    #[default]
    None,
    Sleep,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarStatusDto {
    pub name: String,
    pub installed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub license_disclosure: String,
    /// `POST /v1/sidecars/{name}/install` can install it without further details.
    #[serde(default)]
    pub managed_install: bool,
    /// An install runs now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installing: Option<SidecarProgressDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum_version: Option<String>,
    /// Installed, but too old (or of unknown version) to be started.
    #[serde(default)]
    pub below_minimum: bool,
    /// The version `POST /v1/sidecars/{name}/rollback` returns to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_version: Option<String>,
}

/// How much of a program is loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarProgressDto {
    pub done_bytes: u64,
    /// `0` until the size is known.
    pub total_bytes: u64,
}

/// `POST /v1/sidecars/{name}/check-update`, also with the name `downdeck`. Checking installs
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarUpdateDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<String>,
    /// Send back as `version` to the install route to update.
    pub latest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<String>,
    pub update_available: bool,
    pub download_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarInstallRequest {
    #[serde(default = "default_sidecar_variant")]
    pub variant: String,
    #[serde(default)]
    pub license_accepted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksums_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

fn default_sidecar_variant() -> String {
    "lgpl".to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarApprovePathRequest {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInspectRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "crate::redacted::wire_secret_map"
    )]
    pub headers: BTreeMap<String, Redacted<String>>,
    #[serde(default)]
    pub allow_private_network: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaVariantDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codecs: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
    #[serde(default)]
    pub audio_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInspectResponse {
    pub kind: String,
    pub is_live: bool,
    pub drm_status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drm_systems: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<MediaVariantDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The page has better qualities that need `FFmpeg`, which is not installed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_ffmpeg: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct MediaEnqueueRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format_selector: Option<String>,
    #[serde(default)]
    pub allow_playlist: bool,
    #[serde(default)]
    pub embed_subtitles: bool,
    #[serde(default)]
    pub embed_chapters: bool,
    #[serde(default)]
    pub embed_thumbnail: bool,
    /// `false` refuses an address in a private network. A remote caller never gets there.
    #[serde(default = "default_true")]
    pub allow_private_network: bool,
    /// The title of the video or its page. Shown until `yt-dlp` has given the file its name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Create the download `Paused`; `yt-dlp` starts when it is resumed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub start_paused: bool,
}

/// `POST /v1/streams/inspect`: what a stream offers to the native engine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamInspectRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "crate::redacted::wire_secret_map"
    )]
    pub headers: BTreeMap<String, Redacted<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxySpec>,
    #[serde(default)]
    pub allow_private_network: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    Hls,
    Dash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamVariantDto {
    /// Send back as `variant_id` to save this quality.
    pub id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bandwidth: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codecs: Option<String>,
    pub supported: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamAudioDto {
    /// Send back as `audio_id` to save this track.
    pub id: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub default: bool,
}

/// Either `supported` with the choices, or not with the reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInspectResponse {
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The reason is copy protection (DRM).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drm_protected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<StreamKind>,
    #[serde(default)]
    pub variants: Vec<StreamVariantDto>,
    #[serde(default)]
    pub audio: Vec<StreamAudioDto>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_bytes: Option<u64>,
}

/// `POST /v1/streams`: saves a stream as one `.mp4`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamEnqueueRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referrer_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "crate::redacted::wire_secret_map"
    )]
    pub headers: BTreeMap<String, Redacted<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxySpec>,
    #[serde(default)]
    pub allow_private_network: bool,
    /// A variant id from inspection; the best supported one when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_id: Option<u32>,
    /// An audio id from inspection; the default track when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_title: Option<String>,
    /// Create the download `Paused`; nothing but playlists and keys is fetched until resumed.
    #[serde(default)]
    pub start_paused: bool,
    /// Added to the tag `stream`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// What to make of a completed video or sound file. The new file goes beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MediaRecipe {
    /// The sound as MP3.
    Mp3,
    /// A video that every player knows: MP4 with H.264 and AAC.
    Mp4,
    /// The part between two times, without a change of the quality.
    Cut { start_secs: u64, end_secs: u64 },
    /// Ends the work that runs for this download. One that is not complete is not extracted later,
    /// whatever the settings say.
    Stop,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractDownloadRequest {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::redacted::wire_secret_opt"
    )]
    pub password: Option<Redacted<String>>,
    #[serde(default)]
    pub delete_archive: bool,
    /// Works on a video or sound file instead of an archive. The answer comes when the work starts;
    /// `postproc_status` and `postproc_message` of the download say how it goes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaRecipe>,
    /// The answer comes at once, and `postproc_status` says how it goes. A download that is not
    /// complete yet is extracted when it is.
    #[serde(default)]
    pub background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractDownloadResponse {
    pub format: String,
    pub files_extracted: u64,
    pub bytes_written: u64,
    pub motw_applied: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unwrapped_root: Option<String>,
    pub archive_deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewDownloadResponse {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub is_partial: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_av_engine")]
    pub engine: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<String>,
}

fn default_av_engine() -> String {
    if cfg!(windows) {
        "defender".to_owned()
    } else {
        "clam_av".to_owned()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookConfigDto {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub executable: String,
    #[serde(default)]
    pub args_template: Vec<String>,
    #[serde(default = "default_hook_timeout")]
    pub timeout_secs: u64,
}

const fn default_hook_timeout() -> u64 {
    60
}

impl Default for HookConfigDto {
    fn default() -> Self {
        Self {
            enabled: false,
            executable: String::new(),
            args_template: Vec::new(),
            timeout_secs: default_hook_timeout(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookConfigDto {
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    pub template: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_secret_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telegram_chat_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct PostProcSettingsDto {
    #[serde(default)]
    pub sibling_checksum_autofetch: bool,
    #[serde(default)]
    pub auto_extract: bool,
    #[serde(default)]
    pub delete_archive_after_extract: bool,
    #[serde(default)]
    pub av: AvConfigDto,
    #[serde(default)]
    pub virustotal_enabled: bool,
    #[serde(default)]
    pub hook: HookConfigDto,
    #[serde(default)]
    pub webhooks: Vec<WebhookConfigDto>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct VaultConfiguredView {
    pub virustotal_api_key: bool,
    #[serde(default)]
    pub webhooks: Vec<String>,
    #[serde(default)]
    pub archive_passwords: Vec<String>,
    #[serde(default)]
    pub s3_access_key: bool,
    #[serde(default)]
    pub s3_secret_key: bool,
    #[serde(default)]
    pub hf_token: bool,
    #[serde(default)]
    pub github_token: bool,
    #[serde(default)]
    pub ssh_private_key: bool,
    #[serde(default)]
    pub ssh_passphrase: bool,
    #[serde(default)]
    pub sftp_password: bool,
    #[serde(default)]
    pub ftp_password: bool,
    #[serde(default)]
    pub proxy_password: bool,
    /// The sites with a stored login, such as `https://example.com`.
    #[serde(default)]
    pub site_logins: Vec<String>,
    pub memory_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostProcSettingsView {
    pub settings: PostProcSettingsDto,
    pub vault_configured: VaultConfiguredView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultWriteRequest {
    #[serde(with = "crate::redacted::wire_secret")]
    pub secret: Redacted<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerActionRequest {
    #[serde(default)]
    pub action: SessionPowerActionDto,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerActionResponse {
    pub action: SessionPowerActionDto,
}

/// DNS resolution mode configured via `GET/PUT /v1/network/settings` (`ADR-026`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsModeDto {
    #[default]
    System,
    Cloudflare,
    Quad9,
    Custom,
}

/// Network & VPN kill-switch settings persisted in SQLite `settings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSettingsDto {
    #[serde(default)]
    pub dns_mode: DnsModeDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doh_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doh_bootstrap_ips: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_interface: Option<String>,
    #[serde(default)]
    pub vpn_kill_switch: bool,
    /// For everything outside the own network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxySettingsDto>,
    /// Torrents do not ask the public table of peers (DHT). Off also with a proxy, with an armed
    /// kill switch and for private torrents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_dht: bool,
}

/// The proxy of [`NetworkSettingsDto`]. Its password is in the vault, as `proxy_password`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProxySettingsDto {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Discovered OS network interface returned by `GET /v1/network/interfaces`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkInterfaceDto {
    pub name: String,
    pub friendly_name: String,
    pub index: u32,
    pub ipv6_index: u32,
    #[serde(default)]
    pub ips: Vec<String>,
    pub is_up: bool,
    pub is_loopback: bool,
}

/// Request payload for `POST /v1/protocols/metalink`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetalinkEnqueueRequest {
    /// The document, its address, or several lines with addresses of the same file.
    pub xml_or_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<String>,
    #[serde(default)]
    pub allow_private_network: bool,
}

/// Request payload for `POST /v1/protocols/torrent`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TorrentEnqueueRequest {
    /// A `magnet:` link, or a `.torrent` file in Base64.
    pub magnet_or_torrent_b64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dest_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_files: Option<Vec<usize>>,
    /// How many times its size is uploaded, during the download and after it. `0`: nothing.
    #[serde(default)]
    pub seed_ratio: f64,
    #[serde(default)]
    pub allow_lan_peers: bool,
    #[serde(default)]
    pub allow_private_network: bool,
}

/// Request payload for `POST /v1/sftp/approve-host-key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpApproveHostKeyRequest {
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub key_openssh: String,
}

const fn default_ssh_port() -> u16 {
    22
}

/// Response payload for `POST /v1/sftp/approve-host-key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SftpApproveHostKeyResponse {
    pub host: String,
    pub port: u16,
    pub sha256_fingerprint: String,
}

const fn default_true() -> bool {
    true
}

const fn default_shutdown_timeout_ms() -> u64 {
    5_000
}

fn default_filename_template() -> String {
    "{name}.{ext}".to_owned()
}

// ---------------------------------------------------------------------------------------------
// Phase 6 — remote API keys & cookie sessions
// ---------------------------------------------------------------------------------------------

/// Scope granted to a remote API key (`read` < `control` < `admin`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RemoteScope {
    #[default]
    Read,
    Control,
    Admin,
}

impl RemoteScope {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Control => "control",
            Self::Admin => "admin",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read" => Some(Self::Read),
            "control" => Some(Self::Control),
            "admin" => Some(Self::Admin),
            _ => None,
        }
    }
}

/// `POST /v1/remote/keys` (local IPC only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteKeyCreateRequest {
    pub label: String,
    #[serde(default)]
    pub scope: RemoteScope,
}

/// Response of key creation. `key` is the ONLY time the secret is ever shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteKeyCreateResponse {
    pub id8: String,
    pub label: String,
    pub scope: RemoteScope,
    #[serde(with = "crate::redacted::wire_secret")]
    pub key: Redacted<String>,
}

/// Non-secret view of a stored remote key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteKeyView {
    pub id8: String,
    pub label: String,
    pub scope: RemoteScope,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<i64>,
}

/// `GET /v1/remote/keys`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteKeyListResponse {
    pub items: Vec<RemoteKeyView>,
}

// ---- Phase 7 M7.4b: saved remotes and hand-off (local IPC only) ----

/// `POST /v1/remotes`: saves another daemon. The key goes to the OS credential store and is never
/// returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedRemoteCreateRequest {
    pub label: String,
    /// `https://host[:port]`, with the remote daemon's base path if it has one.
    pub url: String,
    /// SHA-256 of the remote's leaf certificate; without it the OS trust store decides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_sha256: Option<String>,
    #[serde(with = "crate::redacted::wire_secret")]
    pub api_key: Redacted<String>,
}

/// Non-secret view of a saved remote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRemoteView {
    pub id: String,
    pub label: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin_sha256: Option<String>,
    pub created_at: i64,
}

/// `GET /v1/remotes`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRemoteListResponse {
    pub items: Vec<SavedRemoteView>,
}

/// `POST /v1/downloads/{id}/handoff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffRequest {
    pub remote_id: String,
    /// Also sends the download's request headers and cookies. Applies to this request only.
    #[serde(default)]
    pub send_headers: bool,
}

/// The remote accepted the download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffResponse {
    pub handoff: HandoffView,
    /// Names of the headers that were not sent; the site may need them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withheld_headers: Vec<String>,
}

/// Where a download was handed off to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffView {
    pub remote_id: String,
    pub remote_label: String,
    /// The download's id on the remote daemon.
    pub remote_download_id: String,
    pub handed_off_at: i64,
}

// ---- Phase 6 M6.6: plugins (local IPC only) ----

/// Capabilities a plugin asks for (deny-by-default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginCapabilitiesView {
    pub http_get_hosts: Vec<String>,
    pub read_completed_metadata: bool,
}

/// Non-secret description of an installed (or previewed) plugin.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginView {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    /// `"extract"` / `"post_hook"`.
    pub hooks: Vec<String>,
    pub capabilities: PluginCapabilitiesView,
    pub wasm_sha256: String,
    /// `"verified"` or `"unsigned"`.
    pub signature_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signer_fingerprint: Option<String>,
    pub enabled: bool,
    pub installed_at_ms: i64,
    /// Result of re-verifying the installed files now: `"ok"` or a closed error code
    /// (`"tampered_wasm"`, `"unsafe_file"`, ...). Empty for previews.
    #[serde(default)]
    pub integrity: String,
}

/// `GET /v1/plugins`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginListResponse {
    pub items: Vec<PluginView>,
}

/// `POST /v1/plugins/install`. Without `approve_sha256` nothing is installed: the daemon returns a
/// preview the user must approve by repeating the call with the previewed `wasm_sha256`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginInstallRequest {
    /// Directory holding `manifest.json` and the `.wasm` file (read by the daemon).
    pub dir: String,
    #[serde(default)]
    pub allow_unsigned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_sha256: Option<String>,
}

/// Preview or installation result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginInstallResponse {
    pub installed: bool,
    pub plugin: PluginView,
    pub wasm_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrade_from: Option<String>,
}

/// `POST /v1/plugins/{id}/extract` (local-only): runs an enabled `extract` plugin once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginExtractRequest {
    /// `http`/`https` URL without credentials, handed to the plugin as `{"url": …}`.
    pub url: String,
}

/// Result of one `extract` invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginExtractResponse {
    pub plugin_id: String,
    /// The plugin's JSON output. It is untrusted data.
    pub output: serde_json::Value,
    pub http_calls: u32,
    pub fuel_used: u64,
}

/// `POST /v1/auth/session` request body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionRequest {
    #[serde(with = "crate::redacted::wire_secret")]
    pub key: Redacted<String>,
}

/// `POST /v1/auth/session` response (the CSRF token lives only in client memory).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionResponse {
    pub scope: RemoteScope,
    #[serde(with = "crate::redacted::wire_secret")]
    pub csrf: Redacted<String>,
    pub expires_in: u64,
}

/// `GET /v1/auth/session` response (no secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionInfo {
    pub scope: RemoteScope,
    pub expires_in: u64,
}

/// Named download queue configuration with independent concurrency, speed cap, and schedule window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadQueueSpec {
    pub id: String,
    pub name: String,
    pub max_concurrent: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_start_hour: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_end_hour: Option<u8>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for DownloadQueueSpec {
    fn default() -> Self {
        Self {
            id: "default".to_owned(),
            name: "Main Queue".to_owned(),
            max_concurrent: 4,
            max_bps: None,
            schedule_start_hour: None,
            schedule_end_hour: None,
            enabled: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::error::ErrorEnvelope;

    #[test]
    fn enqueue_request_redacts_in_debug_and_roundtrips_over_wire() {
        let mut headers = BTreeMap::new();
        headers.insert(
            "Authorization".to_owned(),
            Redacted::new("Bearer top-secret-jwt".to_owned()),
        );
        headers.insert(
            "Cookie".to_owned(),
            Redacted::new("session=opaque-cookie".to_owned()),
        );

        let req = EnqueueRequest {
            url: "https://example.com/archive.tar.zst".to_owned(),
            referrer_url: Some("https://example.com/releases".to_owned()),
            source_title: None,
            headers,
            dest_dir: None,
            filename: None,
            priority_mode: PriorityMode::HeadTailPreview,
            expected_checksum: Some(ChecksumSpec {
                algo: ChecksumAlgo::Sha256,
                hex: "deadbeef".to_owned(),
            }),
            proxy: Some(ProxySpec {
                scheme: ProxyScheme::Socks5h,
                host: "127.0.0.1".to_owned(),
                port: 1080,
                username: Some("alice".to_owned()),
                password: Some(Redacted::new("proxy-pass-999".to_owned())),
            }),
            max_conns: Some(8),
            max_bps: None,
            allow_private_network: false,
            start_paused: false,
            tags: vec!["iso".to_owned()],
            notes: None,
            allowed_hosts: None,
            idempotency_key: None,
            scheme: SchemeOptions::default(),
        };

        let dbg = format!("{req:?}");
        assert!(!dbg.contains("top-secret-jwt"));
        assert!(!dbg.contains("opaque-cookie"));
        assert!(!dbg.contains("proxy-pass-999"));
        assert!(dbg.contains("[REDACTED]"));

        let wire = serde_json::to_string(&req).expect("serialize wire request");
        let decoded: EnqueueRequest = serde_json::from_str(&wire).expect("deserialize request");
        assert_eq!(
            decoded
                .headers
                .get("Authorization")
                .expect("auth header")
                .expose_secret(),
            "Bearer top-secret-jwt"
        );
        assert_eq!(
            decoded
                .proxy
                .as_ref()
                .expect("proxy")
                .password
                .as_ref()
                .expect("password")
                .expose_secret(),
            "proxy-pass-999"
        );
    }

    #[test]
    fn error_envelope_and_events_roundtrip_json() {
        let err = ErrorEnvelope::new(
            ErrorCode::RefreshIdentityMismatch,
            "Block 0 BLAKE3 mismatch",
            false,
        );
        let err_json = serde_json::to_string(&err).expect("serialize error");
        assert!(err_json.contains("\"REFRESH_IDENTITY_MISMATCH\""));
        let decoded_err: ErrorEnvelope = serde_json::from_str(&err_json).expect("decode error");
        assert_eq!(decoded_err, err);

        let evt = DownloadEvent::ProgressBatch(ProgressBatch {
            seq: 42,
            ts_ms: 1_797_619_200_100,
            global_bps: 125_000_000,
            items: vec![DownloadProgressItem {
                id: "01JTEST".to_owned(),
                downloaded_bytes: 1_048_576,
                total_bytes: Some(10_485_760),
                speed_bps: 125_000_000,
                eta_secs: Some(1),
                active_workers: 4,
                protocol: ProtocolKind::H2,
                segments: vec![SegmentProgress {
                    id: 0,
                    start: 0,
                    end: 10_485_760,
                    cursor: 1_048_576,
                    bps: 125_000_000,
                }],
            }],
        });
        let evt_json = serde_json::to_string(&evt).expect("serialize event");
        assert!(evt_json.contains("\"type\":\"ProgressBatch\""));
        let decoded_evt: DownloadEvent = serde_json::from_str(&evt_json).expect("decode event");
        assert_eq!(decoded_evt, evt);
    }

    #[test]
    fn resume_request_defaults_restart_from_zero_false() {
        let decoded: ResumeRequest = serde_json::from_str("{}").expect("decode default resume");
        assert!(!decoded.restart_from_zero);
    }

    #[test]
    fn a_patch_can_remove_the_speed_limit() {
        for (json, expected) in [
            ("{}", None),
            (r#"{"global_max_bps":null}"#, Some(None)),
            (r#"{"global_max_bps":5}"#, Some(Some(5))),
        ] {
            let patch: SettingsPatch = serde_json::from_str(json).expect("patch");
            assert_eq!(patch.global_max_bps, expected, "{json}");
            assert_eq!(serde_json::to_string(&patch).expect("json"), json);
        }
    }

    #[test]
    fn stats_response_and_rule_applied_roundtrip() {
        let mut by_state = BTreeMap::new();
        by_state.insert("Running".to_owned(), 2);
        by_state.insert("Completed".to_owned(), 50_000);
        let mut by_cat = BTreeMap::new();
        by_cat.insert("ISOs".to_owned(), 10);
        let stats = DownloadStatsResponse {
            counts_by_state: by_state,
            counts_by_category: by_cat,
            global_bps: 125_000_000,
            active: 2,
            queued: 4,
            effective_max_bps: Some(10_000_000),
            throttle_reason: Some(ThrottleReason::Schedule),
            metered_status: MeteredStatus::Metered,
        };
        let raw = serde_json::to_string(&stats).expect("serialize stats");
        let parsed: DownloadStatsResponse = serde_json::from_str(&raw).expect("parse stats");
        assert_eq!(parsed, stats);
        let empty_stats: DownloadStatsResponse =
            serde_json::from_str("{}").expect("forward-compat defaults");
        assert_eq!(empty_stats, DownloadStatsResponse::default());

        let rule_evt = DownloadEvent::RuleApplied {
            id: "01JTEST".to_owned(),
            rule_id: Some("rule-1".to_owned()),
            rule_name: Some("Linux ISOs".to_owned()),
            category: "ISOs".to_owned(),
            dest_dir: "/downloads/isos".to_owned(),
        };
        let raw_evt = serde_json::to_string(&rule_evt).expect("serialize rule event");
        assert!(raw_evt.contains("\"type\":\"RuleApplied\""));
        let parsed_evt: DownloadEvent = serde_json::from_str(&raw_evt).expect("parse rule event");
        assert_eq!(parsed_evt, rule_evt);
    }
}

// ---------------------------------------------------------------------------------------------
// Peers view (`GET /v1/downloads/{id}/peers`, Phase 6 M6.3)
// ---------------------------------------------------------------------------------------------

/// One BitTorrent peer. Only ever present for LOCAL callers: remote callers never receive peer
/// addresses (they are other people's IP addresses).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerInfoView {
    /// `ip:port` of the peer.
    pub addr: String,
    /// Verified payload bytes received from this peer.
    pub bytes_downloaded: u64,
    /// What this peer got from us.
    #[serde(default)]
    pub bytes_uploaded: u64,
    #[serde(default)]
    pub connected: bool,
    /// `true` once the peer was evicted (poisoned piece or SSRF-blocked address).
    pub evicted: bool,
}

/// One BEP-19 WebSeed, identified by host only (the URL path may carry signed tokens).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSeedStatusView {
    /// Host (and port, when not default) of the web seed.
    pub host: String,
    /// Verified payload bytes received from this web seed.
    pub bytes_downloaded: u64,
    /// `true` once the web seed was evicted (poisoned piece or SSRF-blocked address).
    pub evicted: bool,
}

/// `GET /v1/downloads/{id}/peers` response.
///
/// * local IPC callers: `peers` is populated;
/// * remote callers: `peers` is empty and `peers_redacted` is `true`; only `peer_count`, the byte
///   totals and the per-webseed `host` are exposed.
/// * non-torrent downloads: `is_torrent = false` with zero counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadPeersResponse {
    pub id: String,
    pub is_torrent: bool,
    pub peer_count: u32,
    #[serde(default)]
    pub peers: Vec<PeerInfoView>,
    #[serde(default)]
    pub peers_redacted: bool,
    pub bytes_from_peers: u64,
    pub bytes_from_webseeds: u64,
    #[serde(default)]
    pub webseeds: Vec<WebSeedStatusView>,
}

impl DownloadPeersResponse {
    /// Response for a download that is not a torrent.
    #[must_use]
    pub fn not_torrent(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            is_torrent: false,
            peer_count: 0,
            peers: Vec::new(),
            peers_redacted: false,
            bytes_from_peers: 0,
            bytes_from_webseeds: 0,
            webseeds: Vec::new(),
        }
    }

    /// Strips every peer address (remote callers): counts, totals and web-seed hosts stay.
    #[must_use]
    pub fn redacted(mut self) -> Self {
        self.peers.clear();
        self.peers_redacted = true;
        self
    }
}

#[cfg(test)]
mod peers_tests {
    use super::*;

    #[test]
    fn redaction_removes_every_peer_address_but_keeps_counts_and_webseed_hosts() {
        let full = DownloadPeersResponse {
            id: "x".into(),
            is_torrent: true,
            peer_count: 2,
            peers: vec![
                PeerInfoView {
                    addr: "203.0.113.7:6881".into(),
                    bytes_downloaded: 10,
                    bytes_uploaded: 0,
                    connected: true,
                    evicted: false,
                },
                PeerInfoView {
                    addr: "198.51.100.9:51413".into(),
                    bytes_downloaded: 0,
                    bytes_uploaded: 0,
                    connected: true,
                    evicted: true,
                },
            ],
            peers_redacted: false,
            bytes_from_peers: 10,
            bytes_from_webseeds: 5,
            webseeds: vec![WebSeedStatusView {
                host: "mirror.example".into(),
                bytes_downloaded: 5,
                evicted: false,
            }],
        };
        let r = full.clone().redacted();
        assert!(r.peers.is_empty() && r.peers_redacted);
        assert_eq!((r.peer_count, r.bytes_from_peers), (2, 10));
        assert_eq!(r.webseeds, full.webseeds);
        let json = serde_json::to_string(&r).expect("serialize");
        assert!(!json.contains("203.0.113.7") && !json.contains("198.51.100.9"));
        assert!(!DownloadPeersResponse::not_torrent("y").is_torrent);
    }
}
