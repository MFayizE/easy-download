//! Native stream jobs (Phase 7, M7.1): what `/v1/streams/*` does and the job behind a download
//! row whose scheme is [`STREAM_SCHEME`].
//!
//! A job runs in an ordinary runner slot, so queueing, pause, cancel, delete, the kill-switch and
//! shutdown reach it like any other download. Segments are kept in a staging folder beside the
//! target and recorded in SQLite once durable. The assembled file gets the OS download mark and
//! is renamed into place without overwriting. Keys, cookies and headers are never written.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dm_core::error::StorageError;
use dm_core::sanitize::{SafeDestPath, resolve_safe_dest};
use dm_core::traits::{BoxFuture, MetadataStore as _, OriginInfo};
use dm_db::{NewDownloadRecord, ProbeMetadataUpdate, SqliteStore};
use dm_ipc::ApiError;
use dm_net::meter::Connections;
use dm_net::validate_request_url;
use dm_platform::{FileSystemKind, VolumeInfo};
use dm_postproc::media::manifest::{DrmVerdict, inspect_manifest};
use dm_protocol::v1::{
    DownloadEvent, DownloadProgressItem, DownloadState, EnqueueResponse, PriorityMode,
    ProgressBatch, ProtocolKind, StreamAudioDto, StreamEnqueueRequest, StreamInspectRequest,
    StreamInspectResponse, StreamKind, StreamVariantDto,
};
use dm_protocol::{ErrorCode, Redacted};
use dm_protocols::stream::StreamError;
use dm_protocols::stream::engine::{self, Kind, Progress, SegmentLedger, Selection};
use dm_protocols::stream::fetch::{RequestContext, Screen};
use dm_protocols::stream::muxer::{self, TrackInput};
use dm_storage::writer::CompletedWriterSummary;
use dm_storage::{OsFinalizeHooks, execute_finalize};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::warn;

use super::speeds::Speeds;
use super::{
    DownloadManager, EphemeralJobConfig, db_to_api_error, net_to_api_error, now_epoch_ms,
    now_epoch_secs, storage_to_api_error,
};

/// `downloads.scheme` of a native stream job.
pub(super) const STREAM_SCHEME: &str = "stream";
/// Settings-table key prefix of [`StreamDescriptor`].
pub(super) const DESCRIPTOR_KEY: &str = "dl_stream";
const CATEGORY: &str = "Video";
const PROGRESS_INTERVAL: Duration = Duration::from_millis(500);
/// Highest `name (n).mp4` tried when the target name is taken.
const MAX_COLLISION_INDEX: u32 = 999;
const OUTPUT_FILE: &str = "output.ddpart";

/// What is needed, beside the row, to run the job again. It holds nothing secret.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StreamDescriptor {
    variant: Option<u32>,
    audio: Option<u32>,
    /// Of the plan whose segments are in the staging folder.
    fingerprint: String,
    allow_private_network: bool,
}

impl StreamDescriptor {
    fn selection(&self) -> Selection {
        Selection {
            variant: self.variant.map(|v| v as usize),
            audio: self.audio.map(|a| a as usize),
        }
    }
}

/// How a job ends when it does not complete.
struct Failure {
    code: ErrorCode,
    message: String,
    retryable: bool,
}

impl Failure {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retryable: false,
        }
    }
}

/// The stable code and the machine-readable reason of an engine error.
fn classify(error: &StreamError) -> (ErrorCode, &'static str) {
    match error {
        StreamError::Limit(_) => (ErrorCode::PayloadTooLarge, "LIMIT"),
        StreamError::Manifest(_) => (ErrorCode::InvalidUrl, "MANIFEST"),
        StreamError::Live => (ErrorCode::InvalidUrl, "LIVE"),
        StreamError::Drm(_) => (ErrorCode::InvalidUrl, "DRM"),
        StreamError::Unsupported(_) => (ErrorCode::InvalidUrl, "UNSUPPORTED"),
        StreamError::Url(_) => (ErrorCode::InvalidUrl, "URL"),
        StreamError::Key(_) => (ErrorCode::InvalidUrl, "KEY"),
        StreamError::Media(_) => (ErrorCode::InternalError, "MEDIA"),
        StreamError::Net(net) => (net.to_error_code(), "NETWORK"),
        StreamError::Io(_) => (ErrorCode::InternalError, "FILE"),
        StreamError::Cancelled => (ErrorCode::InternalError, "CANCELLED"),
    }
}

/// Whether the stream itself is the reason, as opposed to reaching it.
fn refuses_the_stream(error: &StreamError) -> bool {
    matches!(
        error,
        StreamError::Limit(_)
            | StreamError::Manifest(_)
            | StreamError::Live
            | StreamError::Drm(_)
            | StreamError::Unsupported(_)
    )
}

fn stream_to_api_error(error: StreamError) -> ApiError {
    if let StreamError::Net(net) = error {
        return net_to_api_error(net);
    }
    let (code, reason) = classify(&error);
    let status = if refuses_the_stream(&error) {
        StatusCode::UNPROCESSABLE_ENTITY
    } else {
        StatusCode::BAD_REQUEST
    };
    let mut api = ApiError::new(status, code, error.to_string(), false);
    api.envelope = api
        .envelope
        .with_details(serde_json::json!({ "reason": reason }));
    api
}

impl From<StreamError> for Failure {
    fn from(error: StreamError) -> Self {
        let retryable = matches!(&error, StreamError::Net(net) if net.is_retryable());
        Self {
            code: classify(&error).0,
            message: error.to_string(),
            retryable,
        }
    }
}

impl From<StorageError> for Failure {
    fn from(error: StorageError) -> Self {
        let code = match &error {
            StorageError::InsufficientDiskSpace { .. } => ErrorCode::InsufficientDiskSpace,
            StorageError::Fat32SizeLimit { .. } => ErrorCode::Fat32SizeLimit,
            _ => ErrorCode::InternalError,
        };
        Self::new(code, error.to_string())
    }
}

/// The existing manifest classifier, asked about every playlist in addition to the engine's own
/// DRM decision: either refusal stops the job.
fn drm_screen() -> Screen {
    Arc::new(|body: &[u8], url: &url::Url| {
        let report = inspect_manifest(body, Some(url.as_str()))
            .map_err(|_| StreamError::Limit("playlist larger than 2 MiB"))?;
        match report.drm {
            DrmVerdict::DrmUnsupported { .. } => {
                Err(StreamError::Drm("the playlist or manifest signals DRM"))
            }
            DrmVerdict::Clear | DrmVerdict::ClearKeyAes128 => Ok(()),
        }
    })
}

/// The staging folder of one job, beside its target so that the final rename stays on one volume.
fn staging_dir(dest_dir: &Path, id: &str) -> PathBuf {
    dest_dir.join(format!(".downdeck-{id}.stream"))
}

/// Files this module and the engine write into a staging folder.
fn is_staging_file(name: &str) -> bool {
    name == OUTPUT_FILE
        || (name
            .strip_prefix('t')
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
            && [".seg", ".mp4", ".part"]
                .iter()
                .any(|end| name.ends_with(end)))
}

/// Removes the files a job wrote, then the folder if nothing else is in it. A link in its place
/// is left alone. Returns `false` when something could not be removed.
fn remove_staging(staging: &Path) -> bool {
    let meta = match std::fs::symlink_metadata(staging) {
        Ok(meta) => meta,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    if !meta.is_dir() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(staging) else {
        return false;
    };
    for entry in entries.flatten() {
        let ours = entry.file_name().to_str().is_some_and(is_staging_file);
        if ours && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    std::fs::remove_dir(staging).is_ok()
}

/// Segments stay until the final rename, so a job needs up to twice the size of its result.
fn check_space(volume: &VolumeInfo, estimate: Option<u64>, held: u64) -> Result<(), StorageError> {
    let Some(size) = estimate else {
        return Ok(());
    };
    check_file_size(volume, size)?;
    let needed = size.saturating_mul(2).saturating_sub(held);
    if volume.available_bytes < needed {
        return Err(StorageError::InsufficientDiskSpace {
            needed,
            available: volume.available_bytes,
        });
    }
    Ok(())
}

fn check_file_size(volume: &VolumeInfo, size: u64) -> Result<(), StorageError> {
    if volume.max_file_size.is_some_and(|max| size > max) {
        return Err(StorageError::Fat32SizeLimit { size });
    }
    Ok(())
}

/// `<title or URL name>.mp4`, unless the caller named the file.
fn file_name(requested: Option<&str>, title: Option<&str>, url: &url::Url) -> String {
    if let Some(name) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_owned();
    }
    let from_url = || {
        let last = url.path_segments()?.next_back()?;
        let stem = last.rsplit_once('.').map_or(last, |(stem, _)| stem);
        (!stem.is_empty()).then(|| stem.to_owned())
    };
    let stem = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(from_url)
        .unwrap_or_else(|| "stream".to_owned());
    format!("{stem}.mp4")
}

/// The planned target, or the first `name (n)` beside it that nothing occupies.
fn free_target(planned: &SafeDestPath, overwrite: bool) -> Result<SafeDestPath, Failure> {
    let taken = |path: &Path| std::fs::symlink_metadata(path).is_ok();
    if overwrite || !taken(&planned.final_path()) {
        return Ok(planned.clone());
    }
    for index in 1..=MAX_COLLISION_INDEX {
        let candidate = planned.collision_path(index);
        if !taken(&candidate) {
            let name = candidate
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| Failure::new(ErrorCode::InternalError, "unusable file name"))?;
            return resolve_safe_dest(planned.dest_dir(), name)
                .map_err(|e| Failure::new(e.to_error_code(), e.to_string()));
        }
    }
    Err(Failure::new(
        ErrorCode::Conflict,
        "every numbered variant of the file name is taken",
    ))
}

/// Durable segments of one job, in SQLite.
struct DbLedger {
    store: Arc<SqliteStore>,
    id: String,
}

fn ledger_error(error: impl std::fmt::Display) -> StreamError {
    StreamError::Io(std::io::Error::other(error.to_string()))
}

impl SegmentLedger for DbLedger {
    fn completed(&self) -> BoxFuture<'_, Result<HashSet<(usize, usize)>, StreamError>> {
        Box::pin(async move {
            let rows = self
                .store
                .stream_segments(&self.id)
                .await
                .map_err(ledger_error)?;
            Ok(rows
                .into_iter()
                .map(|(track, seq)| (track as usize, seq as usize))
                .collect())
        })
    }

    fn record(
        &self,
        track: usize,
        segment: usize,
        bytes: u64,
    ) -> BoxFuture<'_, Result<(), StreamError>> {
        Box::pin(async move {
            let track = u32::try_from(track).map_err(ledger_error)?;
            let segment = u32::try_from(segment).map_err(ledger_error)?;
            self.store
                .record_stream_segment(&self.id, track, segment, bytes)
                .await
                .map_err(ledger_error)
        })
    }
}

/// Hashes what it writes, so the finished file is not read a second time.
struct HashingFile {
    file: std::fs::File,
    hash: blake3::Hasher,
    written: u64,
}

impl Write for HashingFile {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.file.write(data)?;
        self.hash.update(&data[..n]);
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Sends progress of one job without segments at most every [`PROGRESS_INTERVAL`].
#[derive(Clone)]
pub(super) struct Reporter {
    id: String,
    events: tokio::sync::broadcast::Sender<DownloadEvent>,
    seq: Arc<std::sync::atomic::AtomicU64>,
    state: Arc<Mutex<(Instant, u64)>>,
    speeds: Speeds,
    protocol: ProtocolKind,
}

impl DownloadManager {
    /// `held`: the bytes that are there already, which do not count for the speed.
    pub(super) fn reporter(&self, id: &str, held: u64) -> Reporter {
        Reporter {
            id: id.to_owned(),
            events: self.events_tx.clone(),
            seq: Arc::clone(&self.progress_seq),
            state: Arc::new(Mutex::new((Instant::now(), held))),
            speeds: self.speeds.clone(),
            protocol: ProtocolKind::Unknown,
        }
    }
}

impl Reporter {
    /// Speeds count from here.
    pub(super) fn begin(&self, done: u64) {
        if let Ok(mut state) = self.state.lock() {
            *state = (Instant::now(), done);
        }
    }

    pub(super) fn over(self, protocol: ProtocolKind) -> Self {
        Self { protocol, ..self }
    }

    pub(super) fn send(&self, done: u64, total: Option<u64>, workers: u8, last: bool) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let elapsed = state.0.elapsed();
        if !last && elapsed < PROGRESS_INTERVAL {
            return;
        }
        let speed = u128::from(done.saturating_sub(state.1)) * 1000 / elapsed.as_millis().max(1);
        let speed = u64::try_from(speed).unwrap_or(u64::MAX);
        *state = (Instant::now(), done);
        drop(state);
        let global_bps = self.speeds.report(&self.id, speed);
        let _ = self
            .events
            .send(DownloadEvent::ProgressBatch(ProgressBatch {
                seq: self.seq.fetch_add(1, Ordering::Relaxed),
                ts_ms: now_epoch_ms(),
                global_bps,
                items: vec![DownloadProgressItem {
                    id: self.id.clone(),
                    downloaded_bytes: done,
                    total_bytes: total,
                    speed_bps: speed,
                    eta_secs: total.and_then(|t| t.saturating_sub(done).checked_div(speed)),
                    active_workers: workers,
                    protocol: self.protocol,
                    segments: Vec::new(),
                }],
            }));
    }
}

/// Everything about one assembled file that finalization needs.
struct Assembled {
    path: PathBuf,
    bytes: u64,
    blake3: String,
}

/// Writes the `.mp4` from the segment files. Blocking.
fn assemble(
    tracks: &[TrackInput],
    output: PathBuf,
    volume: &VolumeInfo,
    report: &Reporter,
    cancel: &CancellationToken,
) -> Result<Assembled, Failure> {
    let layout = muxer::plan_layout(tracks, cancel)?;
    check_file_size(volume, layout.media_bytes())?;
    let file = std::fs::File::create(&output).map_err(StreamError::from)?;
    let mut out = HashingFile {
        file,
        hash: blake3::Hasher::new(),
        written: 0,
    };
    muxer::write_layout(
        tracks,
        &layout,
        &mut out,
        &mut |done, total| report.send(done, Some(total), 1, done == total),
        cancel,
    )?;
    out.file.sync_all().map_err(StreamError::from)?;
    Ok(Assembled {
        path: output,
        bytes: out.written,
        blake3: out.hash.finalize().to_hex().to_string(),
    })
}

impl DownloadManager {
    fn stream_context(
        &self,
        url: &url::Url,
        referrer: Option<String>,
        config: &EphemeralJobConfig,
        cancel: CancellationToken,
    ) -> RequestContext {
        RequestContext {
            transport: Arc::clone(&self.transport),
            origin: url.clone(),
            headers: config.headers.clone(),
            referrer,
            proxy: config.proxy.clone(),
            allow_private_network: config.allow_private_network,
            http3_mode: self.current_settings().http3_mode,
            cancel,
            screen: Some(drm_screen()),
            meter: Arc::default(),
        }
    }

    /// Lists what a stream offers, or says why it cannot be saved.
    pub(super) async fn inspect_stream_request(
        &self,
        req: StreamInspectRequest,
    ) -> Result<StreamInspectResponse, ApiError> {
        let url =
            validate_request_url(&req.url, req.allow_private_network).map_err(net_to_api_error)?;
        let config = request_config(req.headers, req.proxy, req.allow_private_network);
        let context = self.stream_context(
            &url,
            req.referrer_url,
            &config,
            self.shutdown_token.child_token(),
        );
        let found = match engine::inspect(&context, &url).await {
            Ok(found) => found,
            Err(error) if refuses_the_stream(&error) => {
                return Ok(StreamInspectResponse {
                    drm_protected: matches!(error, StreamError::Drm(_)),
                    reason: Some(error.to_string()),
                    ..StreamInspectResponse::default()
                });
            }
            Err(error) => return Err(stream_to_api_error(error)),
        };
        let id = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Ok(StreamInspectResponse {
            supported: true,
            reason: None,
            drm_protected: false,
            kind: Some(match found.kind {
                Kind::Hls => StreamKind::Hls,
                Kind::Dash => StreamKind::Dash,
            }),
            variants: found
                .variants
                .into_iter()
                .map(|v| StreamVariantDto {
                    id: id(v.id),
                    width: v.quality.width,
                    height: v.quality.height,
                    bandwidth: v.quality.bandwidth,
                    codecs: v.quality.codecs,
                    supported: v.supported,
                })
                .collect(),
            audio: found
                .audio
                .into_iter()
                .map(|a| StreamAudioDto {
                    id: id(a.id),
                    name: a.name,
                    language: a.language,
                    default: a.default,
                })
                .collect(),
            duration_ms: Some(found.duration_ms),
            estimated_bytes: found.estimated_bytes,
        })
    }

    /// The file of a new stream download, and the overflow folder if it goes there.
    fn stream_target(
        &self,
        dest_dir: &Path,
        name: &str,
        estimate: Option<u64>,
    ) -> Result<(SafeDestPath, Option<PathBuf>), ApiError> {
        let mut target = resolve_safe_dest(dest_dir, name)
            .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;
        let overflow = self
            .choose_folder(
                target.dest_dir(),
                self.overflow_for_caller().as_deref(),
                |volume| check_space(volume, estimate, 0),
            )
            .map_err(storage_to_api_error)?;
        if let Some(folder) = &overflow {
            target = resolve_safe_dest(folder, name)
                .map_err(|e| ApiError::bad_request(e.to_error_code(), e.to_string()))?;
        }
        Ok((target, overflow))
    }

    /// The quality and the sound that a stream was started with, and whether it may load from the
    /// own network.
    pub(super) async fn stream_choice(
        &self,
        id: &str,
    ) -> Result<(Option<u32>, Option<u32>, bool), ApiError> {
        let key = format!("{DESCRIPTOR_KEY}:{id}");
        let descriptor = self
            .store
            .get_setting(&key)
            .await
            .map_err(db_to_api_error)?
            .and_then(|json| serde_json::from_str::<StreamDescriptor>(&json).ok());
        Ok(descriptor.map_or((None, None, false), |d| {
            (d.variant, d.audio, d.allow_private_network)
        }))
    }

    /// Plans the stream and, only when it can be saved, creates its download. The caller has
    /// already applied the remote-caller rules to `req`.
    pub(super) async fn enqueue_stream_request(
        self: &Arc<Self>,
        req: StreamEnqueueRequest,
    ) -> Result<EnqueueResponse, ApiError> {
        let url =
            validate_request_url(&req.url, req.allow_private_network).map_err(net_to_api_error)?;
        let config = request_config(req.headers, req.proxy, req.allow_private_network);
        let context = self.stream_context(
            &url,
            req.referrer_url.clone(),
            &config,
            self.shutdown_token.child_token(),
        );
        let mut descriptor = StreamDescriptor {
            variant: req.variant_id,
            audio: req.audio_id,
            fingerprint: String::new(),
            allow_private_network: req.allow_private_network,
        };
        let plan = engine::plan(&context, &url, descriptor.selection())
            .await
            .map_err(stream_to_api_error)?;
        descriptor.fingerprint = engine::fingerprint(&plan);
        let estimate = plan.estimated_bytes();

        let dest_dir = req.dest_dir.as_deref().map_or_else(
            || PathBuf::from(&self.current_settings().default_dest_dir),
            PathBuf::from,
        );
        self.refuse_watched(req.dest_dir.as_deref())?;
        let name = file_name(req.filename.as_deref(), req.source_title.as_deref(), &url);
        let (target, overflow) = self.stream_target(&dest_dir, &name, estimate)?;
        let dedup_warning = self
            .store
            .find_dedup_match(Some(&req.url), None)
            .await
            .map_err(db_to_api_error)?;

        let id = uuid::Uuid::now_v7().to_string();
        let json =
            serde_json::to_string(&descriptor).map_err(|e| ApiError::internal(e.to_string()))?;
        self.store
            .set_setting(&format!("{DESCRIPTOR_KEY}:{id}"), json)
            .await
            .map_err(db_to_api_error)?;
        if let Ok(mut map) = self.ephemeral.lock() {
            map.insert(id.clone(), config);
        }
        let final_path = target.final_path();
        let staged = staging_dir(target.dest_dir(), &id).join(OUTPUT_FILE);
        let initial = if req.start_paused {
            DownloadState::Paused
        } else {
            DownloadState::Queued
        };
        let inserted = self
            .store
            .insert_download(NewDownloadRecord {
                id: Some(id.clone()),
                state: initial,
                scheme: STREAM_SCHEME.to_owned(),
                original_url: req.url,
                referrer_url: req.referrer_url,
                source_title: req.source_title,
                filename: final_path.file_name().map_or_else(
                    || "stream.mp4".to_owned(),
                    |n| n.to_string_lossy().into_owned(),
                ),
                dest_dir: target.dest_dir().to_string_lossy().into_owned(),
                final_path: Some(final_path.to_string_lossy().into_owned()),
                temp_path: Some(staged.to_string_lossy().into_owned()),
                total_bytes: estimate,
                priority_mode: PriorityMode::NormalSegmented,
                expected_checksum: None,
                category: CATEGORY.to_owned(),
                tags: std::iter::once("stream".to_owned())
                    .chain(req.tags.iter().cloned())
                    .collect(),
                notes: String::new(),
            })
            .await;
        if let Err(error) = inserted {
            self.scrub_ephemeral(&id);
            let _ = self
                .store
                .delete_setting(&format!("{DESCRIPTOR_KEY}:{id}"))
                .await;
            return Err(db_to_api_error(error));
        }
        if let Some(folder) = &overflow {
            self.tell_overflow(&id, CATEGORY, folder);
        }
        if !req.start_paused {
            self.spawn_download_runner(id.clone(), false);
        }
        Ok(EnqueueResponse {
            id,
            state: initial,
            dedup_warning,
        })
    }

    /// The runner of one stream job: downloads what is missing, assembles, finalizes.
    pub(super) async fn run_stream_job(
        &self,
        id: &str,
        config: EphemeralJobConfig,
        restart_from_zero: bool,
        cancel: &CancellationToken,
        pause_requested: &AtomicBool,
    ) {
        let Ok(detail) = self.store.get_download(id).await else {
            return;
        };
        let mut state = detail.summary.state;
        let Err(failure) = self
            .stream_job(id, config, restart_from_zero, cancel, &mut state)
            .await
        else {
            return;
        };
        if cancel.is_cancelled() {
            // `pause_requested`: this task owns the `Paused` row; `cancel` and `delete` write
            // their own.
            if pause_requested.load(Ordering::SeqCst)
                && self
                    .store
                    .update_state(id, DownloadState::Paused, false, None, None)
                    .await
                    .is_ok()
            {
                self.emit_state_change(id, state, DownloadState::Paused);
            }
            return;
        }
        self.fail_download(id, state, failure.code, failure.message, failure.retryable)
            .await;
    }

    async fn enter_state(
        &self,
        id: &str,
        state: &mut DownloadState,
        next: DownloadState,
    ) -> Result<(), Failure> {
        self.store
            .update_state(id, next, true, None, None)
            .await
            .map_err(|e| Failure::new(ErrorCode::InternalError, e.to_string()))?;
        self.emit_state_change(id, *state, next);
        *state = next;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    async fn stream_job(
        &self,
        id: &str,
        mut config: EphemeralJobConfig,
        restart_from_zero: bool,
        cancel: &CancellationToken,
        state: &mut DownloadState,
    ) -> Result<(), Failure> {
        let internal =
            |e: &dyn std::fmt::Display| Failure::new(ErrorCode::InternalError, e.to_string());
        let detail = self
            .store
            .get_download(id)
            .await
            .map_err(|e| internal(&e))?;
        let key = format!("{DESCRIPTOR_KEY}:{id}");
        let mut descriptor: StreamDescriptor = self
            .store
            .get_setting(&key)
            .await
            .map_err(|e| internal(&e))?
            .and_then(|json| serde_json::from_str(&json).ok())
            .ok_or_else(|| {
                Failure::new(
                    ErrorCode::InternalError,
                    "cannot resume: the stream description is missing",
                )
            })?;
        config.allow_private_network |= descriptor.allow_private_network;
        let url = url::Url::parse(&detail.summary.original_url).map_err(|e| internal(&e))?;
        self.enter_state(id, state, DownloadState::Running).await?;

        let mut context =
            self.stream_context(&url, detail.referrer_url.clone(), &config, cancel.clone());
        context.meter = self.meter(id);
        context.transport = self.paced_transport(id, &config);
        let plan = engine::plan(&context, &url, descriptor.selection()).await?;
        let estimate = plan.estimated_bytes();
        let fingerprint = engine::fingerprint(&plan);
        let planned = resolve_safe_dest(
            Path::new(&detail.summary.dest_dir),
            &detail.summary.filename,
        )
        .map_err(|e| Failure::new(e.to_error_code(), e.to_string()))?;
        let staging = staging_dir(planned.dest_dir(), id);
        if std::fs::symlink_metadata(&staging).is_ok_and(|m| !m.is_dir()) {
            return Err(Failure::new(
                ErrorCode::Conflict,
                "the staging folder of this download is not a folder",
            ));
        }

        // Segments of another plan, or of a run the user wants to repeat, are of no use.
        if restart_from_zero || fingerprint != descriptor.fingerprint {
            remove_staging(&staging);
            self.store
                .reset_progress_for_restart(id)
                .await
                .map_err(|e| internal(&e))?;
            descriptor.fingerprint = fingerprint;
            let json = serde_json::to_string(&descriptor).map_err(|e| internal(&e))?;
            self.store
                .set_setting(&key, json)
                .await
                .map_err(|e| internal(&e))?;
        }
        std::fs::create_dir_all(planned.dest_dir()).map_err(|e| internal(&e))?;
        let volume = self.storage.nearest_volume(planned.dest_dir())?;
        let held = self
            .store
            .get_download(id)
            .await
            .map_err(|e| internal(&e))?
            .summary
            .downloaded_bytes;
        check_space(&volume, estimate, held)?;

        let mut metadata = ProbeMetadataUpdate {
            final_url: url.to_string(),
            filename: detail.summary.filename.clone(),
            dest_dir: detail.summary.dest_dir.clone(),
            final_path: planned.final_path().to_string_lossy().into_owned(),
            temp_path: staging.join(OUTPUT_FILE).to_string_lossy().into_owned(),
            total_bytes: estimate,
            accept_ranges: false,
            etag: None,
            last_modified: None,
            content_type: Some("video/mp4".to_owned()),
            category: CATEGORY.to_owned(),
            priority_mode: PriorityMode::NormalSegmented,
        };
        self.store
            .update_probe_metadata(id, metadata.clone())
            .await
            .map_err(|e| internal(&e))?;

        let report = self.reporter(id, held);
        let parallel = self.stream_parallelism(&url).await;
        let ledger = Arc::new(DbLedger {
            store: Arc::clone(&self.store),
            id: id.to_owned(),
        });
        let workers = u8::try_from(parallel).unwrap_or(u8::MAX);
        let segment_report = report.clone();
        let meter = Arc::clone(&context.meter);
        let connections = Connections {
            active: workers,
            cap: workers,
            cap_learned: false,
        };
        meter.connections(connections);
        let tracks = engine::download(
            &context,
            &plan,
            &staging,
            parallel,
            ledger,
            &move |p: Progress| {
                meter.connections(connections);
                let done = held.saturating_add(p.bytes);
                let total = estimate.map(|t| t.max(done));
                segment_report.send(done, total, workers, p.segments_done == p.segments_total);
            },
        )
        .await?;

        self.enter_state(id, state, DownloadState::Finalizing)
            .await?;
        if let Ok(mut last) = report.state.lock() {
            *last = (Instant::now(), 0);
        }
        let output = staging.join(OUTPUT_FILE);
        let cancel_assembly = cancel.clone();
        let assembled = tokio::task::spawn_blocking(move || {
            assemble(&tracks, output, &volume, &report, &cancel_assembly).map(|file| (file, volume))
        })
        .await
        .map_err(|e| internal(&e))?;
        let (assembled, volume) = assembled?;
        if cancel.is_cancelled() {
            return Err(StreamError::Cancelled.into());
        }

        let overwrite = self.current_settings().overwrite_existing;
        let target = free_target(&planned, overwrite)?;
        metadata.final_path = target.final_path().to_string_lossy().into_owned();
        metadata.total_bytes = Some(assembled.bytes);
        // Recovery after a crash from here on verifies the file against these.
        self.store
            .update_probe_metadata(id, metadata.clone())
            .await
            .map_err(|e| internal(&e))?;
        self.store
            .mark_finalizing_full(id, &assembled.blake3, None, Some(&metadata.final_path))
            .await
            .map_err(|e| internal(&e))?;
        let finalized = finalize(assembled, &volume, &target, &url, &detail, overwrite).await?;
        // Before the row says `Completed`, so that a client never sees a finished job with
        // leftovers. A crash in between is still completed by recovery from the renamed file.
        self.remove_stream_staging(id, planned.dest_dir()).await;
        let place_lock = self.place_locks.lock(id).await;
        self.store
            .mark_completed(id, &finalized.0, finalized.1, &finalized.2)
            .await
            .map_err(|e| internal(&e))?;
        let final_path = self.settle_place(id, finalized.0).await;
        drop(place_lock);
        self.emit_state_change(id, DownloadState::Finalizing, DownloadState::Completed);
        *state = DownloadState::Completed;
        self.emit(DownloadEvent::Completed {
            id: id.to_owned(),
            final_path,
            total_bytes: finalized.1,
            blake3_hex: finalized.2,
        });
        Ok(())
    }

    /// The per-download connection limit, lowered to what this host has been seen to accept.
    async fn stream_parallelism(&self, url: &url::Url) -> usize {
        let configured = self.current_settings().default_max_conns_per_download;
        let learned = match super::host_port_key(url.as_str()) {
            Some(host) => self.store.get_host_max_conns(&host).await.ok().flatten(),
            None => None,
        };
        usize::from(
            learned
                .map_or(configured, |l| l.min(configured))
                .clamp(1, 16),
        )
    }

    /// Removes the staging folder and forgets its segments (completion, cancel, delete).
    pub(super) async fn remove_stream_staging(&self, id: &str, dest_dir: &Path) {
        if remove_staging(&staging_dir(dest_dir, id)) {
            if let Err(error) = self.store.clear_stream_segments(id).await {
                warn!(download_id = %id, %error, "could not clear stream segment records");
            }
        } else {
            warn!(download_id = %id, "could not remove the staging folder of a stream");
        }
    }

    /// Removes what a cancelled or deleted stream has saved. A run that is `busy` can still write
    /// into the folder, so the folder is removed again after the end of that run.
    pub(super) async fn discard_stream(
        self: &Arc<Self>,
        id: &str,
        dest_dir: &Path,
        busy: Option<JoinHandle<()>>,
    ) {
        self.remove_stream_staging(id, dest_dir).await;
        let Some(run) = busy else {
            return;
        };
        let mgr = Arc::clone(self);
        let (id, dest_dir) = (id.to_owned(), dest_dir.to_path_buf());
        tokio::spawn(async move {
            let _ = run.await;
            mgr.remove_stream_staging(&id, &dest_dir).await;
        });
    }

    /// Finishes the cleanup of stream jobs that a crash interrupted.
    pub(super) async fn sweep_stream_staging(&self) {
        match self.store.ended_streams_with_staging().await {
            Ok(rows) => {
                for (id, dest_dir) in rows {
                    self.remove_stream_staging(&id, Path::new(&dest_dir)).await;
                }
            }
            Err(error) => warn!(%error, "could not look for leftover stream staging folders"),
        }
    }
}

fn request_config(
    headers: std::collections::BTreeMap<String, Redacted<String>>,
    proxy: Option<dm_protocol::v1::ProxySpec>,
    allow_private_network: bool,
) -> EphemeralJobConfig {
    EphemeralJobConfig {
        headers,
        proxy,
        allow_private_network,
        max_conns: None,
        explicit_dest_dir: None,
        explicit_filename: None,
        allowed_hosts: None,
    }
}

/// Download mark, then a rename that replaces nothing, then the folder sync. Returns the landed
/// path, size and hash.
async fn finalize(
    assembled: Assembled,
    volume: &VolumeInfo,
    target: &SafeDestPath,
    url: &url::Url,
    detail: &dm_protocol::v1::DownloadDetail,
    overwrite: bool,
) -> Result<(String, u64, String), Failure> {
    let summary = CompletedWriterSummary {
        partial_path: assembled.path,
        total_bytes: assembled.bytes,
        blake3_hex: assembled.blake3,
        fs_kind: volume.fs_kind,
        supports_motw: volume.supports_motw && volume.fs_kind != FileSystemKind::Unknown,
        peak_inflight_bytes: 0,
    };
    let origin = OriginInfo {
        host_url: url.to_string(),
        referrer_url: detail.referrer_url.clone(),
        timestamp_secs: now_epoch_secs(),
    };
    let target = target.clone();
    let landed = tokio::task::spawn_blocking(move || {
        execute_finalize(
            &summary,
            &target,
            &origin,
            None,
            overwrite,
            &OsFinalizeHooks,
        )
    })
    .await
    .map_err(|e| Failure::new(ErrorCode::InternalError, e.to_string()))??;
    Ok((landed.final_path, landed.total_bytes, landed.blake3_hex))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_run_that_still_writes_after_the_cancellation_leaves_no_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mgr = super::super::remote_refresh_tests::manager(dir.path()).await;
        let staging = staging_dir(dir.path(), "id");
        std::fs::create_dir(&staging).expect("staging");
        let (disk_is_free, waiting) = tokio::sync::oneshot::channel::<()>();
        let (wrote, written) = tokio::sync::oneshot::channel::<()>();
        let folder = staging.clone();
        let run = tokio::spawn(async move {
            waiting.await.expect("signal");
            std::fs::create_dir_all(&folder).expect("folder");
            std::fs::write(folder.join("t0-00001.seg"), b"x").expect("segment");
            wrote.send(()).expect("signal");
        });

        mgr.discard_stream("id", dir.path(), Some(run)).await;
        assert!(!staging.exists());
        disk_is_free.send(()).expect("signal");
        written.await.expect("the run ends");

        for _ in 0..500 {
            if !staging.exists() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the folder stayed");
    }

    #[test]
    fn only_files_the_job_writes_are_removed() {
        for name in [
            "output.ddpart",
            "t0-00000.seg",
            "t1-init0.mp4",
            "t0-00001.part",
        ] {
            assert!(is_staging_file(name), "{name}");
        }
        for name in [
            "movie.mp4",
            "t.seg",
            "tax.mp4",
            "t0-notes.txt",
            "output.mp4",
        ] {
            assert!(!is_staging_file(name), "{name}");
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let staging = staging_dir(dir.path(), "id");
        std::fs::create_dir(&staging).expect("staging");
        std::fs::write(staging.join("t0-00000.seg"), b"x").expect("segment");
        std::fs::write(staging.join("keep.txt"), b"x").expect("other");

        assert!(!remove_staging(&staging));

        assert!(staging.join("keep.txt").is_file());
        assert!(!staging.join("t0-00000.seg").exists());
    }

    #[test]
    fn a_job_needs_room_for_twice_its_result() {
        let volume = VolumeInfo {
            fs_kind: FileSystemKind::Ntfs,
            available_bytes: 199,
            max_file_size: None,
            supports_sparse_or_prealloc: true,
            supports_motw: true,
        };
        assert!(check_space(&volume, Some(100), 0).is_err());
        assert!(check_space(&volume, Some(100), 1).is_ok());
        assert!(check_space(&volume, None, 0).is_ok());
    }

    #[test]
    fn file_names_come_from_the_request_the_title_or_the_url() {
        let url = url::Url::parse("https://e.test/shows/ep1.m3u8?token=a").expect("url");
        assert_eq!(file_name(Some("a.mp4"), Some("T"), &url), "a.mp4");
        assert_eq!(file_name(None, Some("The Title"), &url), "The Title.mp4");
        assert_eq!(file_name(None, None, &url), "ep1.mp4");
    }
}
