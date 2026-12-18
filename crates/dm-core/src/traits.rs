use std::collections::BTreeMap;
use std::future::Future;
use std::net::SocketAddr;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use dm_protocol::Redacted;
use dm_protocol::v1::{
    ChecksumAlgo, DownloadDetail, DownloadEvent, DownloadState, DownloadSummary, FilePresence,
    Http3Mode, PriorityMode, ProtocolKind, ProxySpec, RoutingRuleSpec, SearchResponse,
};

use crate::error::{CoreError, DbError, NetError, StorageError};
use crate::sanitize::SafeDestPath;

/// `dyn`-compatible boxed async future alias with zero external runtime deps.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 32-byte `blake3::hazmat` subtree chaining value for an aligned `1 MiB` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedBlockCv {
    pub block_index: u64,
    pub chaining_value: [u8; 32],
}

/// Origin URL metadata passed to storage finalization for OS MOTW tagging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginInfo {
    pub host_url: String,
    pub referrer_url: Option<String>,
    pub timestamp_secs: u64,
}

/// Request parameters for probing a remote HTTP resource.
#[derive(Debug, Clone)]
pub struct ProbeRequest {
    pub url: String,
    pub referrer_url: Option<String>,
    pub headers: BTreeMap<String, Redacted<String>>,
    pub proxy: Option<ProxySpec>,
    pub allow_private_network: bool,
    pub http3_mode: Http3Mode,
}

/// Metadata extracted from a validated HTTP `HEAD` or `Range: bytes=0-0` probe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResponse {
    pub final_url: String,
    pub total_bytes: Option<u64>,
    pub accept_ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_disposition: Option<String>,
    pub content_type: Option<String>,
    pub protocol: ProtocolKind,
    pub ttfb_ms: u64,
}

/// Request parameters for streaming a byte range `[start, end_inclusive]`.
#[derive(Debug, Clone)]
pub struct RangeRequest {
    pub url: String,
    pub referrer_url: Option<String>,
    pub headers: BTreeMap<String, Redacted<String>>,
    pub proxy: Option<ProxySpec>,
    pub allow_private_network: bool,
    pub http3_mode: Http3Mode,
    pub range: Option<(u64, u64)>,
    pub if_range: Option<String>,
}

/// Single chunk yielded by an active byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamChunk {
    pub offset: u64,
    pub data: Bytes,
}

/// Async stream of byte chunks returned by [`HttpTransport::open_range_stream`].
pub trait ByteChunkStream: Send {
    fn next_chunk(&mut self) -> BoxFuture<'_, Option<Result<Bytes, NetError>>>;
    fn negotiated_protocol(&self) -> ProtocolKind;
    fn status_code(&self) -> u16;
    fn content_length(&self) -> Option<u64>;
}

/// **Trait 1 (`DnsResolver`):** Resolves hostnames once for connect-time IP
/// SSRF validation (Phase 1 system DNS -> Phase 5 `hickory-resolver` DoH).
pub trait DnsResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> BoxFuture<'a, Result<Vec<SocketAddr>, NetError>>;
}

/// **Trait 2 (`HttpTransport`):** Encapsulated HTTP/1.1, HTTP/2, and isolated
/// auto-fallback HTTP/3 transport enforcing SSRF, proxies, and manual redirects.
pub trait HttpTransport: Send + Sync {
    fn probe(&self, req: ProbeRequest) -> BoxFuture<'_, Result<ProbeResponse, NetError>>;

    fn open_range_stream(
        &self,
        req: RangeRequest,
    ) -> BoxFuture<'_, Result<Box<dyn ByteChunkStream>, NetError>>;
}

/// Target descriptor passed to [`ProtocolDriver`] (HTTP today; BT/SFTP/S3/HF in Phase 5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTarget {
    pub id: String,
    pub url: String,
    pub scheme: String,
}

/// Completion report returned by a [`ProtocolDriver`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionReport {
    pub final_path: String,
    pub total_bytes: u64,
    pub blake3_hex: String,
}

/// **Trait 3 (`ProtocolDriver`):** Pluggable download protocol driver boundary
/// (`HttpProtocolDriver` in Phase 1; BitTorrent/Metalink/SFTP/S3/HF in Phase 5).
pub trait ProtocolDriver: Send + Sync {
    fn schemes(&self) -> &'static [&'static str];

    fn inspect<'a>(
        &'a self,
        target: &'a DownloadTarget,
    ) -> BoxFuture<'a, Result<ProbeResponse, CoreError>>;

    fn execute<'a>(
        &'a self,
        target: &'a DownloadTarget,
        dest: &'a SafeDestPath,
        storage: Arc<dyn StorageBackend>,
        events: Arc<dyn EventBus>,
    ) -> BoxFuture<'a, Result<CompletionReport, CoreError>>;
}

/// Specification for preparing an `.edpart` file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAllocationSpec {
    pub download_id: String,
    pub dest: SafeDestPath,
    pub total_bytes: Option<u64>,
    pub write_buffer_bytes: usize,
    pub overwrite_existing: bool,
}

/// Opaque handle representing an active prepared `.edpart` writer session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedFileHandle {
    pub download_id: String,
    pub dest: SafeDestPath,
}

/// Result of atomic file finalization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizedFile {
    pub final_path: String,
    pub blake3_hex: String,
    pub total_bytes: u64,
}

/// **Trait 4 (`StorageBackend`):** Bounded coalesced positioned disk writer,
/// `blake3::hazmat` Merkle verifier, OS MOTW, and non-clobbering finalizer.
///
/// Accepts ONLY validated [`SafeDestPath`] inputs — raw untrusted paths are
/// unrepresentable at this boundary.
pub trait StorageBackend: Send + Sync {
    fn prepare(
        &self,
        spec: FileAllocationSpec,
    ) -> BoxFuture<'_, Result<PreparedFileHandle, StorageError>>;

    fn write_chunk<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
        segment_id: u32,
        offset: u64,
        data: Bytes,
    ) -> BoxFuture<'a, Result<(), StorageError>>;

    fn flush_and_sync<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
    ) -> BoxFuture<'a, Result<Vec<VerifiedBlockCv>, StorageError>>;

    fn verify_block<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
        block_index: u64,
        expected_cv: [u8; 32],
    ) -> BoxFuture<'a, Result<bool, StorageError>>;

    fn finalize<'a>(
        &'a self,
        handle: PreparedFileHandle,
        origin: &'a OriginInfo,
        overwrite_existing: bool,
    ) -> BoxFuture<'a, Result<FinalizedFile, StorageError>>;
}

/// **Trait 5 (`IntegrityVerifier`):** Computes and verifies cryptographic hashes
/// (extended in Phase 4 with sibling `.sha256` auto-fetch and opt-in AV/VT hash checks).
pub trait IntegrityVerifier: Send + Sync {
    fn compute_digest<'a>(
        &'a self,
        path: &'a Path,
        algo: ChecksumAlgo,
    ) -> BoxFuture<'a, Result<String, StorageError>>;
}

/// Durable segment checkpoint persisted atomically with block chaining values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentCheckpoint {
    pub segment_id: u32,
    pub start_offset: u64,
    pub end_offset: u64,
    pub verified_cursor: u64,
    pub done: bool,
}

/// **Trait 6 (`MetadataStore`):** Single-writer SQLite WAL actor + read pool contract.
pub trait MetadataStore: Send + Sync {
    fn get_download<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<DownloadDetail, DbError>>;

    fn list_downloads<'a>(
        &'a self,
        state: Option<DownloadState>,
        category: Option<&'a str>,
        limit: u32,
        cursor: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<DownloadSummary>, DbError>>;

    fn search_history<'a>(
        &'a self,
        query: &'a str,
        presence: Option<FilePresence>,
        limit: u32,
        offset: u32,
    ) -> BoxFuture<'a, Result<SearchResponse, DbError>>;

    fn commit_checkpoint<'a>(
        &'a self,
        download_id: &'a str,
        downloaded_bytes: u64,
        segments: &'a [SegmentCheckpoint],
        block_cvs: &'a [VerifiedBlockCv],
    ) -> BoxFuture<'a, Result<(), DbError>>;

    fn mark_finalizing<'a>(
        &'a self,
        download_id: &'a str,
        computed_blake3: &'a str,
    ) -> BoxFuture<'a, Result<(), DbError>>;

    fn mark_completed<'a>(
        &'a self,
        download_id: &'a str,
        final_path: &'a str,
        total_bytes: u64,
        computed_blake3: &'a str,
    ) -> BoxFuture<'a, Result<(), DbError>>;

    fn list_rules(&self) -> BoxFuture<'_, Result<Vec<RoutingRuleSpec>, DbError>>;
}

/// **Trait 7 (`EventBus`):** Bounded broadcast event publisher feeding `/v1/events`.
pub trait EventBus: Send + Sync {
    fn publish(&self, event: DownloadEvent);
}

/// Input evaluated by [`SmartRouter`].
#[derive(Debug, Clone)]
pub struct RouteInput<'a> {
    pub url: &'a str,
    pub raw_filename: &'a str,
    pub content_type: Option<&'a str>,
    pub total_bytes: Option<u64>,
    pub date_iso: &'a str,
    pub explicit_dest_dir: Option<&'a Path>,
    pub requested_priority: Option<PriorityMode>,
}

/// Output produced by [`SmartRouter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteDecision {
    pub dest: SafeDestPath,
    pub category: String,
    pub priority_mode: PriorityMode,
    pub matched_rule_id: Option<String>,
}

/// **Trait 8 (`SmartRouter`):** Pure rule-based destination, filename-template & priority router.
pub trait SmartRouter: Send + Sync {
    fn route(&self, input: &RouteInput<'_>) -> Result<RouteDecision, CoreError>;
}

/// **Trait 9 (`PostProcessor`):** Ordered post-finalization pipeline hook
/// (checksum verification in Phase 1; safe archive extraction, FFmpeg, webhooks in Phase 4).
pub trait PostProcessor: Send + Sync {
    fn name(&self) -> &'static str;

    fn process<'a>(
        &'a self,
        download_id: &'a str,
        finalized: &'a FinalizedFile,
    ) -> BoxFuture<'a, Result<(), CoreError>>;
}

/// Explicit deny-by-default capability grant for Phase 6 WASM plugins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginCapabilities {
    pub allowed_hosts: Vec<String>,
    pub read_only_paths: Vec<String>,
    pub max_memory_bytes: usize,
    pub max_fuel: u64,
}

/// **Trait 10 (`PluginHost`):** Phase 6 capability-sandboxed WASM plugin boundary.
pub trait PluginHost: Send + Sync {
    fn list_plugins(&self) -> Vec<String>;

    fn register_capabilities(
        &self,
        plugin_id: &str,
        caps: PluginCapabilities,
    ) -> Result<(), CoreError>;
}
