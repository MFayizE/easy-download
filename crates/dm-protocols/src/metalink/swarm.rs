//! Concurrent multi-mirror swarming coordinator over `dm-net`
//! (`SecureHttpTransport`) with independent per-mirror SSRF/redirect/proxy/NIC
//! enforcement, in-memory piece verification, poisoned-mirror eviction, OS MOTW
//! tagging, and non-clobbering atomic finalization (`T23`).

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use dm_core::error::NetError;
use dm_core::traits::RangeRequest;
use dm_net::SecureHttpTransport;
use dm_platform::{OriginMetadata, PlatformError, VolumeInfo, apply_motw, probe_volume};
use dm_protocol::PARTIAL_FILE_EXTENSION;
use dm_protocol::v1::{Http3Mode, ProxySpec};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::hooks::Hooks;
use crate::metalink::parser::{
    MetalinkFile, MetalinkHash, MetalinkHashAlgo, MetalinkPieces, validate_metalink_filename,
};

const DEFAULT_MAX_CONCURRENCY: usize = 4;
const HARD_MAX_CONCURRENCY: usize = 8;
const MAX_SWARM_INFLIGHT_BYTES: u64 = 32 * 1024 * 1024;
const DEFAULT_MAX_PIECE_ATTEMPTS: u32 = 8;
const MAX_TRANSIENT_FAILURES_PER_MIRROR: u32 = 2;

/// Configuration for [`MultiMirrorSwarm`].
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)] // independent feature switches, not a state machine
pub struct SwarmConfig {
    /// Maximum concurrent piece transfers (`1..=8`, default `4`).
    pub max_concurrency: usize,
    /// Maximum retry attempts for a single piece before failing.
    pub max_piece_attempts: u32,
    /// Passed independently to `dm-net` on every mirror request (`false` default).
    pub allow_private_network: bool,
    /// Optional proxy applied independently to every mirror request.
    pub proxy: Option<ProxySpec>,
    /// HTTP/3 negotiation mode applied to every mirror request.
    pub http3_mode: Http3Mode,
    /// Optional referrer URL attached for OS MOTW metadata.
    pub referrer_url: Option<String>,
    /// Replace an existing file at the destination (`false` default: non-clobbering).
    pub overwrite_existing: bool,
    /// Unix timestamp for OS MOTW metadata (`0` uses current wall-clock time).
    pub origin_timestamp_secs: u64,
    /// Resume support: keep `.ddpart` on cancel/failure, re-verify already-downloaded pieces
    /// against the manifest hashes (skipping the good ones) and accept an already-complete,
    /// verified destination file instead of failing with `DestinationExists`.
    pub resume: bool,
    /// Keep the `.ddpart` when a transfer is cancelled / paused / fails (so a later `resume: true`
    /// run can re-verify it) without changing how an existing destination file is treated.
    pub keep_partial: bool,
    /// Gets the progress. The speed limit is the one of the transport.
    pub hooks: Hooks,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            max_piece_attempts: DEFAULT_MAX_PIECE_ATTEMPTS,
            allow_private_network: false,
            proxy: None,
            http3_mode: Http3Mode::Auto,
            referrer_url: None,
            overwrite_existing: false,
            origin_timestamp_secs: 0,
            resume: false,
            keep_partial: false,
            hooks: Hooks::default(),
        }
    }
}

/// Errors produced by [`MultiMirrorSwarm::download`].
#[derive(Debug, thiserror::Error)]
pub enum SwarmError {
    #[error("invalid metalink manifest: {0}")]
    InvalidManifest(String),
    #[error("all mirrors exhausted for piece {piece_index}: {last_error}")]
    AllMirrorsExhausted {
        piece_index: u64,
        last_error: String,
    },
    #[error("full-file {algo:?} hash mismatch (expected {expected}, computed {computed})")]
    FullFileHashMismatch {
        algo: MetalinkHashAlgo,
        expected: String,
        computed: String,
    },
    #[error("downloaded size mismatch (expected {expected}, actual {actual})")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("destination already exists: {0}")]
    DestinationExists(PathBuf),
    #[error("unsafe destination path: {0}")]
    UnsafeDestination(String),
    #[error("download cancelled")]
    Cancelled,
    #[error("platform error: {0}")]
    Platform(#[from] PlatformError),
    #[error("network error: {0}")]
    Net(#[from] NetError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Completion telemetry returned by [`MultiMirrorSwarm::download`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmReport {
    pub final_path: PathBuf,
    pub total_bytes: u64,
    pub piece_count: u64,
    pub verified_full_hash: Option<MetalinkHash>,
    /// Distinct mirrors evicted because they delivered bytes failing a hash check.
    pub poisoned_mirrors: Vec<String>,
    /// Distinct mirrors evicted because `dm-net` refused them via SSRF policy.
    pub ssrf_blocked_mirrors: Vec<String>,
    /// Verified committed bytes attributed to each healthy mirror URL.
    pub bytes_per_mirror: BTreeMap<String, u64>,
}

#[derive(Debug, Clone)]
struct MirrorState {
    url: String,
    transient_failures: u32,
    evicted: bool,
}

#[derive(Debug, Clone)]
struct PieceTask {
    index: u64,
    start: u64,
    end_inclusive: u64,
    expected_hex: String,
    attempts: u32,
    tried_mirrors: HashSet<usize>,
}

enum PieceOutcome {
    Verified {
        start: u64,
        mirror_idx: usize,
        bytes: Vec<u8>,
    },
    HashMismatch {
        piece: PieceTask,
        mirror_idx: usize,
    },
    SsrfBlocked {
        piece: PieceTask,
        mirror_idx: usize,
        reason: String,
    },
    Failed {
        piece: PieceTask,
        mirror_idx: usize,
        permanent_mirror_error: bool,
        reason: String,
    },
    Cancelled,
}

/// RAII guard that removes `.ddpart` on any early error or cancellation return.
struct PartialFileGuard {
    path: Option<PathBuf>,
    /// Keep the partial file when dropped early (pause / kill-switch / transient failure).
    retain: bool,
}

impl PartialFileGuard {
    const fn new(path: PathBuf, retain: bool) -> Self {
        Self {
            path: Some(path),
            retain,
        }
    }

    fn disarm(&mut self) {
        self.path = None;
    }

    /// A non-recoverable inconsistency: the partial file must go even when resuming.
    const fn discard(&mut self) {
        self.retain = false;
    }
}

impl Drop for PartialFileGuard {
    fn drop(&mut self) {
        if !self.retain
            && let Some(ref p) = self.path
        {
            let _ = fs::remove_file(p);
        }
    }
}

/// Re-hashes every piece already present in `path`; `true` = piece matches its manifest hash.
fn verify_existing_pieces(
    path: &Path,
    algo: MetalinkHashAlgo,
    piece_length: u64,
    total_bytes: u64,
    hashes: &[String],
) -> Result<Vec<bool>, std::io::Error> {
    let file = File::open(path)?;
    let mut ok = Vec::with_capacity(hashes.len());
    for (i, expected) in hashes.iter().enumerate() {
        let start = (i as u64).saturating_mul(piece_length);
        let end = start.saturating_add(piece_length).min(total_bytes);
        let Ok(len) = usize::try_from(end.saturating_sub(start)) else {
            ok.push(false);
            continue;
        };
        let mut buf = vec![0u8; len];
        let mut read = 0usize;
        while read < len {
            let n = dm_platform::read_at_offset(&file, start + read as u64, &mut buf[read..])?;
            if n == 0 {
                break;
            }
            read += n;
        }
        ok.push(read == len && algo.compute_hex(&buf).eq_ignore_ascii_case(expected));
    }
    Ok(ok)
}

/// Multi-mirror swarming coordinator backed by a single [`SecureHttpTransport`].
pub struct MultiMirrorSwarm {
    transport: SecureHttpTransport,
    config: SwarmConfig,
}

impl MultiMirrorSwarm {
    pub fn new(transport: SecureHttpTransport, config: SwarmConfig) -> Self {
        let mut cfg = config;
        cfg.max_concurrency = cfg.max_concurrency.clamp(1, HARD_MAX_CONCURRENCY);
        Self {
            transport,
            config: cfg,
        }
    }

    /// Downloads `file` into `dest_dir`, verifying piece and full-file digests,
    /// applying OS MOTW before rename, and exposing the file atomically via
    /// non-clobbering rename (unless `overwrite_existing == true`).
    #[allow(clippy::too_many_lines)]
    /// Resume helper: an already-landed destination file of the exact declared size whose
    /// full-file hash (when the manifest carries one) verifies is accepted as complete.
    async fn already_complete(
        &self,
        file: &MetalinkFile,
        final_path: &Path,
    ) -> Result<Option<SwarmReport>, SwarmError> {
        let meta = fs::metadata(final_path)?;
        if !meta.is_file() || file.size != Some(meta.len()) {
            return Ok(None);
        }
        let verified = if let Some(full_hash) = &file.preferred_hash {
            let (path, algo) = (final_path.to_path_buf(), full_hash.algo);
            let computed = tokio::task::spawn_blocking(move || algo.compute_file_hex(&path))
                .await
                .map_err(|e| SwarmError::Io(std::io::Error::other(format!("hash task: {e}"))))??;
            if !computed.eq_ignore_ascii_case(&full_hash.hex) {
                return Ok(None);
            }
            Some(full_hash.clone())
        } else {
            None
        };
        Ok(Some(SwarmReport {
            final_path: final_path.to_path_buf(),
            total_bytes: meta.len(),
            piece_count: 0,
            verified_full_hash: verified,
            poisoned_mirrors: Vec::new(),
            ssrf_blocked_mirrors: Vec::new(),
            bytes_per_mirror: BTreeMap::new(),
        }))
    }

    #[allow(clippy::too_many_lines)]
    pub async fn download(
        &self,
        file: &MetalinkFile,
        dest_dir: &Path,
        cancel: CancellationToken,
    ) -> Result<SwarmReport, SwarmError> {
        if file.mirrors.is_empty() {
            return Err(SwarmError::InvalidManifest(
                "metalink file has zero mirrors".to_owned(),
            ));
        }
        let validated_name = validate_metalink_filename(&file.name)
            .map_err(|e| SwarmError::InvalidManifest(e.to_string()))?;

        let final_path = prepare_safe_target_path(dest_dir, &validated_name)?;
        if !self.config.overwrite_existing && fs::symlink_metadata(&final_path).is_ok() {
            if self.config.resume
                && let Some(done) = self.already_complete(file, &final_path).await?
            {
                return Ok(done);
            }
            return Err(SwarmError::DestinationExists(final_path));
        }
        let part_path = make_partial_path(&final_path);
        let volume = probe_volume(final_path.parent().unwrap_or(dest_dir))?;
        if let (Some(max_fs), Some(expected)) = (volume.max_file_size, file.size)
            && expected > max_fs
        {
            return Err(SwarmError::Platform(PlatformError::Unsupported(format!(
                "file size {expected} bytes exceeds volume maximum {max_fs} bytes (e.g. FAT32 4 GiB limit)"
            ))));
        }

        let mut guard = PartialFileGuard::new(
            part_path.clone(),
            self.config.resume || self.config.keep_partial,
        );
        let mut poisoned_mirrors: Vec<String> = Vec::new();
        let mut ssrf_blocked_mirrors: Vec<String> = Vec::new();
        let mut bytes_per_mirror: BTreeMap<String, u64> = BTreeMap::new();

        let (total_bytes, piece_count, origin_mirror, full_hash_already_verified) =
            match (&file.pieces, file.size) {
                (Some(pieces), Some(expected_total)) if expected_total > 0 => {
                    let (tb, pc, om) = self
                        .download_piece_swarm(
                            file,
                            pieces,
                            expected_total,
                            &part_path,
                            &volume,
                            &cancel,
                            &mut poisoned_mirrors,
                            &mut ssrf_blocked_mirrors,
                            &mut bytes_per_mirror,
                        )
                        .await?;
                    (tb, pc, om, false)
                }
                _ => {
                    let (tb, pc, om) = self
                        .download_mirror_failover(
                            file,
                            &part_path,
                            &cancel,
                            &mut poisoned_mirrors,
                            &mut ssrf_blocked_mirrors,
                            &mut bytes_per_mirror,
                        )
                        .await?;
                    (tb, pc, om, file.preferred_hash.is_some())
                }
            };

        let verified_full_hash = if full_hash_already_verified {
            file.preferred_hash.clone()
        } else if let Some(ref full_hash) = file.preferred_hash {
            let p_clone = part_path.clone();
            let algo = full_hash.algo;
            let computed = tokio::task::spawn_blocking(move || algo.compute_file_hex(&p_clone))
                .await
                .map_err(|e| SwarmError::Io(std::io::Error::other(format!("hash task: {e}"))))??;
            if !computed.eq_ignore_ascii_case(&full_hash.hex) {
                guard.discard();
                return Err(SwarmError::FullFileHashMismatch {
                    algo,
                    expected: full_hash.hex.clone(),
                    computed,
                });
            }
            Some(full_hash.clone())
        } else {
            None
        };

        let ts = if self.config.origin_timestamp_secs == 0 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs()
        } else {
            self.config.origin_timestamp_secs
        };
        let motw_meta = OriginMetadata {
            host_url: origin_mirror,
            referrer_url: self.config.referrer_url.clone(),
            timestamp_secs: ts,
        };
        if let Err(err) = apply_motw(&part_path, &motw_meta)
            && volume.supports_motw
        {
            return Err(SwarmError::Platform(err));
        }

        if self.config.overwrite_existing {
            dm_platform::rename_replace(&part_path, &final_path)?;
        } else {
            dm_platform::rename_noreplace(&part_path, &final_path)?;
        }
        guard.disarm();
        let _ = dm_platform::sync_parent_dir(&final_path);

        Ok(SwarmReport {
            final_path,
            total_bytes,
            piece_count,
            verified_full_hash,
            poisoned_mirrors,
            ssrf_blocked_mirrors,
            bytes_per_mirror,
        })
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn download_piece_swarm(
        &self,
        file: &MetalinkFile,
        pieces: &MetalinkPieces,
        total_bytes: u64,
        part_path: &Path,
        volume: &VolumeInfo,
        cancel: &CancellationToken,
        poisoned_mirrors: &mut Vec<String>,
        ssrf_blocked_mirrors: &mut Vec<String>,
        bytes_per_mirror: &mut BTreeMap<String, u64>,
    ) -> Result<(u64, u64, String), SwarmError> {
        let expected_pieces = total_bytes.div_ceil(pieces.piece_length);
        if expected_pieces != pieces.hashes.len() as u64 {
            return Err(SwarmError::InvalidManifest(
                "piece hash count does not match file size".to_owned(),
            ));
        }

        // Piece-verified resume: reuse a same-sized `.ddpart`, hash what is there, fetch the rest.
        let reuse = self.config.resume
            && fs::metadata(part_path).is_ok_and(|m| m.is_file() && m.len() == total_bytes);
        let part_file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(!reuse)
            .open(part_path)?;
        let mut already_verified = vec![false; pieces.hashes.len()];
        if reuse {
            let (p, algo, plen, hashes) = (
                part_path.to_path_buf(),
                pieces.algo,
                pieces.piece_length,
                pieces.hashes.clone(),
            );
            already_verified = tokio::task::spawn_blocking(move || {
                verify_existing_pieces(&p, algo, plen, total_bytes, &hashes)
            })
            .await
            .map_err(|e| SwarmError::Io(std::io::Error::other(format!("verify task: {e}"))))??;
        } else {
            dm_platform::prepare_partial_file(&part_file, total_bytes, volume.fs_kind)?;
        }

        let mut mirrors: Vec<MirrorState> = file
            .mirrors
            .iter()
            .map(|m| MirrorState {
                url: m.url.clone(),
                transient_failures: 0,
                evicted: false,
            })
            .collect();

        let mut queue: VecDeque<PieceTask> = pieces
            .hashes
            .iter()
            .enumerate()
            .filter(|(i, _)| !already_verified.get(*i).copied().unwrap_or(false))
            .map(|(i, hex)| {
                let idx = i as u64;
                let start = idx.saturating_mul(pieces.piece_length);
                let end_exclusive = start.saturating_add(pieces.piece_length).min(total_bytes);
                PieceTask {
                    index: idx,
                    start,
                    end_inclusive: end_exclusive - 1,
                    expected_hex: hex.clone(),
                    attempts: 0,
                    tried_mirrors: HashSet::new(),
                }
            })
            .collect();

        let total_pieces = pieces.hashes.len() as u64;
        let mut completed_pieces = already_verified.iter().filter(|v| **v).count() as u64;
        let missing: u64 = queue.iter().map(|p| p.end_inclusive - p.start + 1).sum();
        let mut done = total_bytes.saturating_sub(missing);
        self.config.hooks.report(done, Some(total_bytes));
        let mut rr_cursor = 0usize;
        let mut first_healthy_mirror: Option<String> = None;
        let mut last_error = String::from("no healthy mirrors available");
        let mut in_flight: JoinSet<PieceOutcome> = JoinSet::new();

        let effective_concurrency = self.config.max_concurrency.min(
            usize::try_from((MAX_SWARM_INFLIGHT_BYTES / pieces.piece_length.max(1)).max(1))
                .unwrap_or(1),
        );

        while completed_pieces < total_pieces {
            if cancel.is_cancelled() {
                in_flight.abort_all();
                return Err(SwarmError::Cancelled);
            }

            while in_flight.len() < effective_concurrency && !queue.is_empty() {
                let Some(mut piece) = queue.pop_front() else {
                    break;
                };
                if piece.attempts >= self.config.max_piece_attempts {
                    in_flight.abort_all();
                    return Err(SwarmError::AllMirrorsExhausted {
                        piece_index: piece.index,
                        last_error,
                    });
                }
                let Some(mirror_idx) =
                    pick_next_mirror(&mirrors, &mut rr_cursor, &piece.tried_mirrors)
                else {
                    // If no healthy mirror remains at all, fail fast.
                    if mirrors.iter().all(|m| m.evicted) {
                        in_flight.abort_all();
                        return Err(SwarmError::AllMirrorsExhausted {
                            piece_index: piece.index,
                            last_error,
                        });
                    }
                    // Otherwise allow retrying a surviving healthy mirror (reset tried set).
                    piece.tried_mirrors.clear();
                    let Some(retry_idx) =
                        pick_next_mirror(&mirrors, &mut rr_cursor, &piece.tried_mirrors)
                    else {
                        in_flight.abort_all();
                        return Err(SwarmError::AllMirrorsExhausted {
                            piece_index: piece.index,
                            last_error,
                        });
                    };
                    piece.tried_mirrors.insert(retry_idx);
                    piece.attempts = piece.attempts.saturating_add(1);
                    spawn_piece_worker(
                        &mut in_flight,
                        self.transport.clone(),
                        self.config.clone(),
                        mirrors[retry_idx].url.clone(),
                        retry_idx,
                        piece,
                        pieces.algo,
                        total_bytes,
                        cancel.clone(),
                    );
                    continue;
                };

                piece.tried_mirrors.insert(mirror_idx);
                piece.attempts = piece.attempts.saturating_add(1);
                spawn_piece_worker(
                    &mut in_flight,
                    self.transport.clone(),
                    self.config.clone(),
                    mirrors[mirror_idx].url.clone(),
                    mirror_idx,
                    piece,
                    pieces.algo,
                    total_bytes,
                    cancel.clone(),
                );
            }

            let Some(join_res) = in_flight.join_next().await else {
                break;
            };
            let outcome = join_res
                .map_err(|e| SwarmError::Io(std::io::Error::other(format!("piece task: {e}"))))?;

            match outcome {
                PieceOutcome::Verified {
                    start,
                    mirror_idx,
                    bytes,
                } => {
                    // Single-owner-thread positioned write (safe on Windows seek_write).
                    dm_platform::write_all_at_offset(&part_file, start, &bytes)?;
                    let url = &mirrors[mirror_idx].url;
                    if first_healthy_mirror.is_none() {
                        first_healthy_mirror = Some(url.clone());
                    }
                    let entry = bytes_per_mirror.entry(url.clone()).or_insert(0);
                    *entry = entry.saturating_add(bytes.len() as u64);
                    completed_pieces = completed_pieces.saturating_add(1);
                    done = done.saturating_add(bytes.len() as u64);
                    self.config.hooks.report(done, Some(total_bytes));
                }
                PieceOutcome::HashMismatch { piece, mirror_idx } => {
                    let bad_url = mirrors[mirror_idx].url.clone();
                    tracing::warn!(
                        piece_index = piece.index,
                        mirror = %bad_url,
                        "metalink piece hash mismatch; discarding bytes and evicting poisoned mirror"
                    );
                    mirrors[mirror_idx].evicted = true;
                    push_unique(poisoned_mirrors, bad_url);
                    "piece hash mismatch (poisoned mirror evicted)".clone_into(&mut last_error);
                    queue.push_front(piece);
                }
                PieceOutcome::SsrfBlocked {
                    piece,
                    mirror_idx,
                    reason,
                } => {
                    let blocked_url = mirrors[mirror_idx].url.clone();
                    tracing::warn!(
                        piece_index = piece.index,
                        mirror = %blocked_url,
                        reason = %reason,
                        "metalink mirror rejected by dm-net SSRF guard"
                    );
                    mirrors[mirror_idx].evicted = true;
                    push_unique(ssrf_blocked_mirrors, blocked_url);
                    last_error = format!("SSRF blocked: {reason}");
                    queue.push_front(piece);
                }
                PieceOutcome::Failed {
                    piece,
                    mirror_idx,
                    permanent_mirror_error,
                    reason,
                } => {
                    let m = &mut mirrors[mirror_idx];
                    m.transient_failures = m.transient_failures.saturating_add(1);
                    if permanent_mirror_error
                        || m.transient_failures >= MAX_TRANSIENT_FAILURES_PER_MIRROR
                    {
                        m.evicted = true;
                    }
                    last_error = reason;
                    queue.push_back(piece);
                }
                PieceOutcome::Cancelled => {
                    in_flight.abort_all();
                    return Err(SwarmError::Cancelled);
                }
            }

            if !queue.is_empty() && mirrors.iter().all(|m| m.evicted) {
                let pending_idx = queue.front().map_or(0, |p| p.index);
                in_flight.abort_all();
                return Err(SwarmError::AllMirrorsExhausted {
                    piece_index: pending_idx,
                    last_error,
                });
            }
        }

        part_file.sync_all()?;
        dm_platform::finalize_partial_attributes(&part_file, volume.fs_kind);
        drop(part_file);

        let origin = first_healthy_mirror.unwrap_or_else(|| file.mirrors[0].url.clone());
        Ok((total_bytes, total_pieces, origin))
    }

    async fn download_mirror_failover(
        &self,
        file: &MetalinkFile,
        part_path: &Path,
        cancel: &CancellationToken,
        poisoned_mirrors: &mut Vec<String>,
        ssrf_blocked_mirrors: &mut Vec<String>,
        bytes_per_mirror: &mut BTreeMap<String, u64>,
    ) -> Result<(u64, u64, String), SwarmError> {
        let mut last_error = String::from("no healthy mirrors available");

        for mirror in &file.mirrors {
            if cancel.is_cancelled() {
                return Err(SwarmError::Cancelled);
            }

            let req = RangeRequest {
                url: mirror.url.clone(),
                referrer_url: self.config.referrer_url.clone(),
                headers: BTreeMap::new(),
                proxy: self.config.proxy.clone(),
                allow_private_network: self.config.allow_private_network,
                http3_mode: self.config.http3_mode,
                range: None,
                if_range: None,
            };

            let mut stream = match self
                .transport
                .open_range_stream_with_cancel(req, cancel.clone())
                .await
            {
                Ok(s) => s,
                Err(NetError::SsrfBlocked(reason)) => {
                    push_unique(ssrf_blocked_mirrors, mirror.url.clone());
                    last_error = format!("SSRF blocked: {reason}");
                    continue;
                }
                Err(NetError::Cancelled) => return Err(SwarmError::Cancelled),
                Err(err) => {
                    last_error = err.to_string();
                    continue;
                }
            };

            let mut out = File::create(part_path)?;
            let mut written = 0u64;
            let mut failed = false;

            while let Some(chunk_res) = stream.next_chunk().await {
                match chunk_res {
                    Ok(chunk) => {
                        if let Some(expected_total) = file.size
                            && written.saturating_add(chunk.len() as u64) > expected_total
                        {
                            "mirror sent more bytes than declared size".clone_into(&mut last_error);
                            failed = true;
                            break;
                        }
                        out.write_all(&chunk)?;
                        written = written.saturating_add(chunk.len() as u64);
                        self.config.hooks.report(written, file.size);
                        let turn = self.transport.pacer().take(chunk.len());
                        if cancel.run_until_cancelled(turn).await.is_none() {
                            return Err(SwarmError::Cancelled);
                        }
                    }
                    Err(NetError::Cancelled) => return Err(SwarmError::Cancelled),
                    Err(err) => {
                        last_error = err.to_string();
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                continue;
            }
            if let Some(expected_total) = file.size
                && written != expected_total
            {
                last_error = format!("size mismatch (expected {expected_total}, got {written})");
                continue;
            }
            out.sync_all()?;
            drop(out);

            if let Some(ref full_hash) = file.preferred_hash {
                let p_clone = part_path.to_path_buf();
                let algo = full_hash.algo;
                let computed = tokio::task::spawn_blocking(move || algo.compute_file_hex(&p_clone))
                    .await
                    .map_err(|e| {
                        SwarmError::Io(std::io::Error::other(format!("hash task: {e}")))
                    })??;
                if !computed.eq_ignore_ascii_case(&full_hash.hex) {
                    push_unique(poisoned_mirrors, mirror.url.clone());
                    "full-file hash mismatch on mirror".clone_into(&mut last_error);
                    continue;
                }
            }

            bytes_per_mirror.insert(mirror.url.clone(), written);
            return Ok((written, 1, mirror.url.clone()));
        }

        Err(SwarmError::AllMirrorsExhausted {
            piece_index: 0,
            last_error,
        })
    }
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn spawn_piece_worker(
    in_flight: &mut JoinSet<PieceOutcome>,
    transport: SecureHttpTransport,
    config: SwarmConfig,
    mirror_url: String,
    mirror_idx: usize,
    piece: PieceTask,
    algo: MetalinkHashAlgo,
    total_bytes: u64,
    cancel: CancellationToken,
) {
    in_flight.spawn(async move {
        let expected_len_u64 = piece
            .end_inclusive
            .saturating_sub(piece.start)
            .saturating_add(1);
        let Ok(expected_len) = usize::try_from(expected_len_u64) else {
            return PieceOutcome::Failed {
                piece,
                mirror_idx,
                permanent_mirror_error: true,
                reason: "piece length exceeds addressable memory".to_owned(),
            };
        };

        let req = RangeRequest {
            url: mirror_url,
            referrer_url: config.referrer_url,
            headers: BTreeMap::new(),
            proxy: config.proxy,
            allow_private_network: config.allow_private_network,
            http3_mode: config.http3_mode,
            range: Some((piece.start, piece.end_inclusive)),
            if_range: None,
        };

        let opened = transport.open_range_stream_with_cancel(req, cancel.clone());
        let mut stream = match opened.await {
            Ok(s) => s,
            Err(NetError::SsrfBlocked(reason)) => {
                return PieceOutcome::SsrfBlocked {
                    piece,
                    mirror_idx,
                    reason,
                };
            }
            Err(NetError::Cancelled) => return PieceOutcome::Cancelled,
            Err(err) => {
                let permanent = matches!(
                    err,
                    NetError::HttpStatus {
                        status: 403 | 404 | 410 | 416
                    }
                );
                return PieceOutcome::Failed {
                    piece,
                    mirror_idx,
                    permanent_mirror_error: permanent,
                    reason: err.to_string(),
                };
            }
        };

        let is_full_file = piece.start == 0 && piece.end_inclusive.saturating_add(1) == total_bytes;
        let status = stream.status_code();
        if status != 206 && !(is_full_file && status == 200) {
            return PieceOutcome::Failed {
                piece,
                mirror_idx,
                permanent_mirror_error: true,
                reason: format!("mirror returned HTTP {status} instead of 206 for ranged piece"),
            };
        }

        let mut buf = Vec::with_capacity(expected_len);
        while let Some(chunk_res) = stream.next_chunk().await {
            match chunk_res {
                Ok(chunk) => {
                    if buf.len().saturating_add(chunk.len()) > expected_len {
                        return PieceOutcome::Failed {
                            piece,
                            mirror_idx,
                            permanent_mirror_error: true,
                            reason: "mirror exceeded requested piece byte range".to_owned(),
                        };
                    }
                    buf.extend_from_slice(&chunk);
                    let turn = transport.pacer().take(chunk.len());
                    if cancel.run_until_cancelled(turn).await.is_none() {
                        return PieceOutcome::Cancelled;
                    }
                }
                Err(NetError::Cancelled) => return PieceOutcome::Cancelled,
                Err(err) => {
                    return PieceOutcome::Failed {
                        piece,
                        mirror_idx,
                        permanent_mirror_error: false,
                        reason: err.to_string(),
                    };
                }
            }
        }

        if buf.len() != expected_len {
            return PieceOutcome::Failed {
                piece,
                mirror_idx,
                permanent_mirror_error: false,
                reason: format!(
                    "short piece read (expected {expected_len} bytes, got {})",
                    buf.len()
                ),
            };
        }

        let computed = algo.compute_hex(&buf);
        if !computed.eq_ignore_ascii_case(&piece.expected_hex) {
            // Drop corrupted buffer before returning so poisoned bytes are never written.
            drop(buf);
            return PieceOutcome::HashMismatch { piece, mirror_idx };
        }

        PieceOutcome::Verified {
            start: piece.start,
            mirror_idx,
            bytes: buf,
        }
    });
}

fn pick_next_mirror(
    mirrors: &[MirrorState],
    cursor: &mut usize,
    tried: &HashSet<usize>,
) -> Option<usize> {
    let n = mirrors.len();
    if n == 0 {
        return None;
    }
    for offset in 0..n {
        let idx = (*cursor + offset) % n;
        if !mirrors[idx].evicted && !tried.contains(&idx) {
            *cursor = (idx + 1) % n;
            return Some(idx);
        }
    }
    None
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}

fn prepare_safe_target_path(dest_dir: &Path, validated_name: &str) -> Result<PathBuf, SwarmError> {
    if dest_dir.as_os_str().is_empty() {
        return Err(SwarmError::UnsafeDestination(
            "destination directory cannot be empty".to_owned(),
        ));
    }
    fs::create_dir_all(dest_dir)?;
    let canonical_root = dest_dir.canonicalize()?;

    let rel = Path::new(validated_name);
    for comp in rel.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(SwarmError::UnsafeDestination(format!(
                "non-normal path component in `{validated_name}`"
            )));
        }
    }

    let final_path = dest_dir.join(rel);
    if let Some(parent) = final_path.parent()
        && parent != dest_dir
    {
        // Refuse to traverse or create through a pre-existing symlink directory.
        let mut cur = dest_dir.to_path_buf();
        if let Some(rel_parent) = rel.parent() {
            for seg in rel_parent.components() {
                if let Component::Normal(s) = seg {
                    cur.push(s);
                    match fs::symlink_metadata(&cur) {
                        Ok(meta) => {
                            if meta.file_type().is_symlink() || !meta.is_dir() {
                                return Err(SwarmError::UnsafeDestination(format!(
                                    "refusing symlink or non-directory segment `{}`",
                                    cur.display()
                                )));
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            fs::create_dir(&cur)?;
                        }
                        Err(e) => return Err(SwarmError::Io(e)),
                    }
                }
            }
        }
        let canonical_parent = parent.canonicalize()?;
        if !canonical_parent.starts_with(&canonical_root) {
            return Err(SwarmError::UnsafeDestination(
                "resolved destination escapes dest_dir".to_owned(),
            ));
        }
    }

    Ok(final_path)
}

fn make_partial_path(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".");
    os.push(PARTIAL_FILE_EXTENSION);
    PathBuf::from(os)
}
