use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dm_core::error::{CoreError, StorageError};
use dm_core::sanitize::SafeDestPath;
use dm_core::traits::{FinalizedFile, OriginInfo};
use dm_platform::{OriginMetadata, PlatformError};
use dm_protocol::v1::ChecksumSpec;

use crate::integrity::verify_file_checksum_sync;
use crate::writer::CompletedWriterSummary;

const DEFAULT_RETRY_BACKOFF_MS: [u64; 5] = [25, 50, 100, 250, 500];
const DEFAULT_MAX_RETRY_DURATION: Duration = Duration::from_secs(5);
const MAX_COLLISION_INDEX: u32 = 999;

/// Injectable finalization hooks allowing deterministic unit testing of Windows
/// Defender sharing-violation retries and non-clobbering collision loops.
pub trait FinalizeHooks: Send + Sync {
    fn apply_motw(&self, path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError>;
    fn rename_noreplace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError>;
    fn rename_replace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError>;
    fn sync_parent_dir(&self, path: &Path) -> Result<(), PlatformError>;
    fn retry_backoff_ms(&self) -> &'static [u64] {
        &DEFAULT_RETRY_BACKOFF_MS
    }
    fn max_retry_duration(&self) -> Duration {
        DEFAULT_MAX_RETRY_DURATION
    }
}

/// Production OS implementation of [`FinalizeHooks`] delegating strictly to `dm-platform`.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsFinalizeHooks;

impl FinalizeHooks for OsFinalizeHooks {
    fn apply_motw(&self, path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
        dm_platform::apply_motw(path, meta)
    }

    fn rename_noreplace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError> {
        dm_platform::rename_noreplace(src, dst)
    }

    fn rename_replace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError> {
        dm_platform::rename_replace(src, dst)
    }

    fn sync_parent_dir(&self, path: &Path) -> Result<(), PlatformError> {
        dm_platform::sync_parent_dir(path)
    }
}

/// Executes the strict causal finalization pipeline after the writer thread has
/// flushed, `sync_data()`'d, computed `< 1 ms` BLAKE3, and closed `.ddpart`:
///
/// 1. Optional user-requested `SHA-256` / `SHA-512` / `MD5` / `BLAKE3` check
///    (preserving `.ddpart` on mismatch).
/// 2. Apply CRLF-safe OS MOTW to `.ddpart` **BEFORE** rename (failing closed
///    if MOTW fails on an ADS/xattr-supporting volume).
/// 3. Non-clobbering atomic rename across `final_path`, then `collision_path(1..=999)`
///    when `overwrite_existing == false`, with bounded exponential backoff retry
///    for transient sharing-violation / access-denied locks.
/// 4. Unix parent directory `fsync()`.
pub fn execute_finalize(
    summary: &CompletedWriterSummary,
    dest: &SafeDestPath,
    origin: &OriginInfo,
    expected_checksum: Option<&ChecksumSpec>,
    overwrite_existing: bool,
    hooks: &dyn FinalizeHooks,
) -> Result<FinalizedFile, StorageError> {
    if let Some(expected) = expected_checksum {
        verify_file_checksum_sync(&summary.partial_path, expected, Some(&summary.blake3_hex))
            .map_err(|e| match e {
                CoreError::ChecksumMismatch { expected, computed } => {
                    StorageError::ChecksumMismatch { expected, computed }
                }
                other => StorageError::Io(other.to_string()),
            })?;
    }

    let motw_meta = OriginMetadata {
        host_url: origin.host_url.clone(),
        referrer_url: origin.referrer_url.clone(),
        timestamp_secs: origin.timestamp_secs,
    };

    if let Err(err) = hooks.apply_motw(&summary.partial_path, &motw_meta)
        && summary.supports_motw
    {
        return Err(StorageError::MotwFailed(err.to_string()));
    }

    let landed_path = if overwrite_existing {
        let target = dest.final_path();
        rename_with_sharing_backoff(&summary.partial_path, &target, true, hooks)?;
        target
    } else {
        rename_non_clobbering_loop(&summary.partial_path, dest, hooks)?
    };

    hooks
        .sync_parent_dir(&landed_path)
        .map_err(|e| StorageError::Io(e.to_string()))?;

    Ok(FinalizedFile {
        final_path: landed_path.to_string_lossy().into_owned(),
        blake3_hex: summary.blake3_hex.clone(),
        total_bytes: summary.total_bytes,
    })
}

fn rename_non_clobbering_loop(
    src: &Path,
    dest: &SafeDestPath,
    hooks: &dyn FinalizeHooks,
) -> Result<PathBuf, StorageError> {
    let primary = dest.final_path();
    match rename_with_sharing_backoff(src, &primary, false, hooks) {
        Ok(()) => return Ok(primary),
        Err(StorageError::AlreadyExists) => {}
        Err(other) => return Err(other),
    }

    for index in 1..=MAX_COLLISION_INDEX {
        let candidate = dest.collision_path(index);
        match rename_with_sharing_backoff(src, &candidate, false, hooks) {
            Ok(()) => return Ok(candidate),
            Err(StorageError::AlreadyExists) => {}
            Err(other) => return Err(other),
        }
    }

    Err(StorageError::AlreadyExists)
}

fn rename_with_sharing_backoff(
    src: &Path,
    dst: &Path,
    overwrite: bool,
    hooks: &dyn FinalizeHooks,
) -> Result<(), StorageError> {
    let started = Instant::now();
    let schedule = hooks.retry_backoff_ms();
    let max_dur = hooks.max_retry_duration();
    let mut attempt: usize = 0;

    loop {
        let res = if overwrite {
            hooks.rename_replace(src, dst)
        } else {
            hooks.rename_noreplace(src, dst)
        };

        match res {
            Ok(()) => return Ok(()),
            Err(PlatformError::AlreadyExists) => return Err(StorageError::AlreadyExists),
            Err(err) if is_transient_sharing_lock(&err) && started.elapsed() < max_dur => {
                let delay_ms = schedule
                    .get(attempt)
                    .copied()
                    .or_else(|| schedule.last().copied())
                    .unwrap_or(25);
                attempt += 1;
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            Err(err) => return Err(StorageError::Io(err.to_string())),
        }
    }
}

fn is_transient_sharing_lock(err: &PlatformError) -> bool {
    match err {
        PlatformError::Win32 { code, .. } => *code == 32 || *code == 5,
        PlatformError::Io(io_err) => {
            io_err.kind() == std::io::ErrorKind::PermissionDenied
                || matches!(io_err.raw_os_error(), Some(32 | 5))
        }
        _ => false,
    }
}
