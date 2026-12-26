use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use dm_core::error::StorageError;
use dm_core::sanitize::SafeDestPath;
use dm_core::traits::{
    BoxFuture, FileAllocationSpec, FinalizedFile, OriginInfo, PreparedFileHandle, StorageBackend,
    VerifiedBlockCv,
};
use dm_platform::{FAT32_MAX_FILE_SIZE, FileSystemKind, PlatformError, VolumeInfo};
use dm_protocol::v1::ChecksumSpec;
use tokio::sync::oneshot;
use tracing::debug;

use crate::finalize::{FinalizeHooks, OsFinalizeHooks, execute_finalize};
use crate::writer::{DownloadWriterHandle, MoveTarget};

/// Default safety free-space headroom required before allocating (`64 MiB`).
pub const DEFAULT_FREE_SPACE_MARGIN_BYTES: u64 = 64 * 1024 * 1024;

/// Injectable filesystem prober enabling deterministic FAT32 / `ENOSPC` testing.
pub trait VolumeProber: Send + Sync {
    fn probe_volume(&self, dir: &Path) -> Result<VolumeInfo, PlatformError>;

    /// Whether a rename can move a file between two existing folders.
    fn same_volume(&self, a: &Path, b: &Path) -> Result<bool, PlatformError> {
        dm_platform::same_volume(a, b)
    }
}

/// Production OS volume prober calling [`dm_platform::probe_volume`].
#[derive(Debug, Default, Clone, Copy)]
pub struct OsVolumeProber;

impl VolumeProber for OsVolumeProber {
    fn probe_volume(&self, dir: &Path) -> Result<VolumeInfo, PlatformError> {
        dm_platform::probe_volume(dir)
    }
}

/// Production [`StorageBackend`] implementing reduced-copy bounded coalesced
/// positioned writes, `blake3::hazmat` Merkle folding, CRLF-safe OS MOTW, and
/// TOCTOU-safe non-clobbering atomic completion rename.
pub struct CoalescedPositionedStorage {
    prober: Arc<dyn VolumeProber>,
    hooks: Arc<dyn FinalizeHooks>,
    free_space_margin_bytes: u64,
    artificial_write_delay: Option<Duration>,
    writers: Mutex<HashMap<String, Arc<DownloadWriterHandle>>>,
    peak_bytes_history: Mutex<HashMap<String, usize>>,
}

impl std::fmt::Debug for CoalescedPositionedStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoalescedPositionedStorage")
            .field("free_space_margin_bytes", &self.free_space_margin_bytes)
            .finish_non_exhaustive()
    }
}

impl Default for CoalescedPositionedStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl CoalescedPositionedStorage {
    /// Creates a production storage backend using real OS probes and finalization hooks.
    pub fn new() -> Self {
        Self {
            prober: Arc::new(OsVolumeProber),
            hooks: Arc::new(OsFinalizeHooks),
            free_space_margin_bytes: DEFAULT_FREE_SPACE_MARGIN_BYTES,
            artificial_write_delay: None,
            writers: Mutex::new(HashMap::new()),
            peak_bytes_history: Mutex::new(HashMap::new()),
        }
    }

    /// Creates a storage backend with custom volume prober, finalization hooks,
    /// free-space margin, and optional artificial write delay (for deterministic
    /// fault-injection & backpressure testing).
    pub fn with_test_hooks(
        prober: Arc<dyn VolumeProber>,
        hooks: Arc<dyn FinalizeHooks>,
        free_space_margin_bytes: u64,
        artificial_write_delay: Option<Duration>,
    ) -> Self {
        Self {
            prober,
            hooks,
            free_space_margin_bytes,
            artificial_write_delay,
            writers: Mutex::new(HashMap::new()),
            peak_bytes_history: Mutex::new(HashMap::new()),
        }
    }

    /// Returns peak buffered in-flight bytes observed for `download_id`.
    pub fn peak_inflight_bytes(&self, download_id: &str) -> Option<usize> {
        if let Ok(active) = self.writers.lock()
            && let Some(w) = active.get(download_id)
        {
            return Some(w.peak_inflight_bytes());
        }
        self.peak_bytes_history
            .lock()
            .ok()
            .and_then(|h| h.get(download_id).copied())
    }

    /// The volume of `dir`, or of the nearest folder above it that exists.
    pub fn nearest_volume(&self, dir: &Path) -> Result<VolumeInfo, StorageError> {
        self.prober
            .probe_volume(nearest_folder(dir))
            .map_err(|e| StorageError::Io(e.to_string()))
    }

    /// Whether files in the two folders need a copy to get from one to the other. `false` when
    /// that cannot be told.
    pub fn on_other_volume(&self, a: &Path, b: &Path) -> bool {
        self.prober
            .same_volume(nearest_folder(a), nearest_folder(b))
            .is_ok_and(|same| !same)
    }

    /// Lets the running download write to `dest` as well and copies what it has so far. The
    /// receiver says when `dest` holds everything; then [`Self::end_move`] is due.
    pub async fn begin_move(
        &self,
        handle: &PreparedFileHandle,
        dest: SafeDestPath,
        total_bytes: Option<u64>,
    ) -> Result<oneshot::Receiver<Result<(), StorageError>>, StorageError> {
        let writer = self.get_writer(&handle.download_id)?;
        let prober = Arc::clone(&self.prober);
        let margin = self.free_space_margin_bytes;
        // A drive may have to wake up first.
        let target = tokio::task::spawn_blocking(move || {
            open_move_target(prober.as_ref(), margin, &dest, total_bytes)
        })
        .await
        .map_err(|e| StorageError::Io(format!("move task panicked: {e}")))??;
        writer.begin_move(target).await
    }

    /// Goes on with the new file (`keep`) or with the first one, and deletes the other. After an
    /// error the first one is still in use.
    pub async fn end_move(
        &self,
        handle: &PreparedFileHandle,
        keep: bool,
    ) -> Result<(), StorageError> {
        self.get_writer(&handle.download_id)?.end_move(keep).await
    }

    /// Whether a file of `total` bytes fits on `volume` with the safety margin.
    pub fn check_volume(&self, volume: &VolumeInfo, total: u64) -> Result<(), StorageError> {
        check_fits(volume, total, 0, self.free_space_margin_bytes)
    }

    /// Seeds previously checkpointed `1 MiB` block chaining values into an active
    /// writer session when resuming from SQLite.
    pub async fn seed_verified_blocks(
        &self,
        handle: &PreparedFileHandle,
        blocks: Vec<(u64, [u8; 32])>,
    ) -> Result<(), StorageError> {
        let writer = self.get_writer(&handle.download_id)?;
        writer.seed_completed_blocks(blocks).await
    }

    /// Flushes, `sync_data()`s, and closes the writer handle for pause/cancel
    /// so OS file handles on `.ddpart` are released immediately.
    pub async fn close_for_pause(
        &self,
        handle: PreparedFileHandle,
    ) -> Result<Vec<VerifiedBlockCv>, StorageError> {
        let writer_arc = {
            let mut map = self
                .writers
                .lock()
                .map_err(|_| StorageError::Io("storage writers lock poisoned".to_owned()))?;
            map.remove(&handle.download_id).ok_or_else(|| {
                StorageError::Io(format!(
                    "no active writer found for download {}",
                    handle.download_id
                ))
            })?
        };
        let writer = Arc::try_unwrap(writer_arc).map_err(|_| {
            StorageError::Io(
                "cannot close writer while concurrent write_chunk calls are in flight".to_owned(),
            )
        })?;
        writer.pause_and_close().await
    }

    /// Stage 1 of W5-safe finalization: flushes, `sync_data()`s, folds exact
    /// standard BLAKE3 in `< 1 ms` in RAM, closes `.ddpart`, and returns
    /// [`crate::writer::CompletedWriterSummary`] so the daemon can persist
    /// `computed_blake3` inside `Verifying -> Finalizing` SQLite transaction
    /// **before** calling [`Self::commit_finalize`].
    pub async fn finish_writer_for_finalize(
        &self,
        handle: PreparedFileHandle,
    ) -> Result<crate::writer::CompletedWriterSummary, StorageError> {
        let writer_arc = {
            let mut map = self
                .writers
                .lock()
                .map_err(|_| StorageError::Io("storage writers lock poisoned".to_owned()))?;
            map.remove(&handle.download_id).ok_or_else(|| {
                StorageError::Io(format!(
                    "no active writer found for download {}",
                    handle.download_id
                ))
            })?
        };

        let writer = Arc::try_unwrap(writer_arc).map_err(|_| {
            StorageError::Io(
                "cannot finalize while concurrent write_chunk calls are in flight".to_owned(),
            )
        })?;

        let summary = writer.finish_and_close().await?;
        if let Ok(mut hist) = self.peak_bytes_history.lock() {
            hist.insert(handle.download_id, summary.peak_inflight_bytes);
        }
        Ok(summary)
    }

    /// Stage 2 of W5-safe finalization: verifies optional user-requested checksum,
    /// applies CRLF-safe OS MOTW, executes non-clobbering atomic rename, and
    /// fsyncs parent directory on Unix.
    pub async fn commit_finalize(
        &self,
        summary: crate::writer::CompletedWriterSummary,
        dest: dm_core::sanitize::SafeDestPath,
        origin: OriginInfo,
        expected_checksum: Option<ChecksumSpec>,
        overwrite_existing: bool,
    ) -> Result<FinalizedFile, StorageError> {
        let hooks = Arc::clone(&self.hooks);
        tokio::task::spawn_blocking(move || {
            execute_finalize(
                &summary,
                &dest,
                &origin,
                expected_checksum.as_ref(),
                overwrite_existing,
                hooks.as_ref(),
            )
        })
        .await
        .map_err(|e| StorageError::Io(format!("finalize task panicked: {e}")))?
    }

    /// Finalizes `handle` with an optional user-requested checksum verification
    /// (`SHA-256` / `SHA-512` / `MD5` / `BLAKE3`) before applying OS MOTW and
    /// atomic rename.
    pub async fn finalize_with_checksum(
        &self,
        handle: PreparedFileHandle,
        origin: &OriginInfo,
        expected_checksum: Option<&ChecksumSpec>,
        overwrite_existing: bool,
    ) -> Result<FinalizedFile, StorageError> {
        let writer_arc = {
            let mut map = self
                .writers
                .lock()
                .map_err(|_| StorageError::Io("storage writers lock poisoned".to_owned()))?;
            map.remove(&handle.download_id).ok_or_else(|| {
                StorageError::Io(format!(
                    "no active writer found for download {}",
                    handle.download_id
                ))
            })?
        };

        let writer = Arc::try_unwrap(writer_arc).map_err(|_| {
            StorageError::Io(
                "cannot finalize while concurrent write_chunk calls are in flight".to_owned(),
            )
        })?;

        let summary = writer.finish_and_close().await?;
        if let Ok(mut hist) = self.peak_bytes_history.lock() {
            hist.insert(handle.download_id.clone(), summary.peak_inflight_bytes);
        }

        let dest = handle.dest.clone();
        let origin_owned = origin.clone();
        let expected_owned = expected_checksum.cloned();
        let hooks = Arc::clone(&self.hooks);

        tokio::task::spawn_blocking(move || {
            execute_finalize(
                &summary,
                &dest,
                &origin_owned,
                expected_owned.as_ref(),
                overwrite_existing,
                hooks.as_ref(),
            )
        })
        .await
        .map_err(|e| StorageError::Io(format!("finalize task panicked: {e}")))?
    }

    fn get_writer(&self, download_id: &str) -> Result<Arc<DownloadWriterHandle>, StorageError> {
        let map = self
            .writers
            .lock()
            .map_err(|_| StorageError::Io("storage writers lock poisoned".to_owned()))?;
        map.get(download_id).cloned().ok_or_else(|| {
            StorageError::Io(format!("no active writer found for download {download_id}"))
        })
    }
}

fn nearest_folder(dir: &Path) -> &Path {
    dir.ancestors()
        .find(|d| d.is_dir())
        .unwrap_or_else(|| Path::new("."))
}

/// `there` is what the file already takes on the volume.
fn check_fits(
    volume: &VolumeInfo,
    total: u64,
    there: u64,
    margin: u64,
) -> Result<(), StorageError> {
    let too_large = (volume.fs_kind == FileSystemKind::Fat32 && total > FAT32_MAX_FILE_SIZE)
        || volume.max_file_size.is_some_and(|max| total > max);
    if too_large {
        return Err(StorageError::Fat32SizeLimit { size: total });
    }
    let needed = total.saturating_sub(there).saturating_add(margin);
    if volume.available_bytes < needed {
        return Err(StorageError::InsufficientDiskSpace {
            needed,
            available: volume.available_bytes,
        });
    }
    Ok(())
}

fn open_move_target(
    prober: &dyn VolumeProber,
    margin: u64,
    dest: &SafeDestPath,
    total_bytes: Option<u64>,
) -> Result<MoveTarget, StorageError> {
    let io = |e: std::io::Error| StorageError::Io(e.to_string());
    fs::create_dir_all(dest.dest_dir()).map_err(io)?;
    let volume = prober
        .probe_volume(dest.dest_dir())
        .map_err(|e| StorageError::Io(e.to_string()))?;
    if let Some(total) = total_bytes {
        check_fits(&volume, total, 0, margin)?;
    }
    let partial_path: PathBuf = dest.partial_path();
    // Left by a move that a crash ended. Its bytes must not become part of this file.
    match fs::remove_file(&partial_path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(e)),
        _ => {}
    }
    let file = OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open(&partial_path)
        .map_err(io)?;
    if let Some(total) = total_bytes
        && let Err(e) = dm_platform::prepare_partial_file(&file, total, volume.fs_kind)
    {
        drop(file);
        let _ = fs::remove_file(&partial_path);
        return Err(StorageError::Io(e.to_string()));
    }
    Ok(MoveTarget {
        file,
        partial_path,
        fs_kind: volume.fs_kind,
        supports_motw: volume.supports_motw,
    })
}

impl StorageBackend for CoalescedPositionedStorage {
    fn prepare(
        &self,
        spec: FileAllocationSpec,
    ) -> BoxFuture<'_, Result<PreparedFileHandle, StorageError>> {
        Box::pin(async move {
            let dest_parent = spec
                .dest
                .final_path()
                .parent()
                .map_or_else(|| spec.dest.dest_dir().to_path_buf(), Path::to_path_buf);

            fs::create_dir_all(&dest_parent).map_err(|e| StorageError::Io(e.to_string()))?;

            let vol = self
                .prober
                .probe_volume(&dest_parent)
                .map_err(|e| StorageError::Io(e.to_string()))?;

            let partial_path = spec.dest.partial_path();
            if let Some(total) = spec.total_bytes {
                // A download that goes on needs room for the rest only.
                let there = dm_platform::allocated_size(&partial_path).unwrap_or(0);
                check_fits(&vol, total, there, self.free_space_margin_bytes)?;
            }

            let file = OpenOptions::new()
                .create(true)
                .read(true)
                .write(true)
                .truncate(false)
                .open(&partial_path)
                .map_err(|e| StorageError::Io(e.to_string()))?;

            if let Some(total) = spec.total_bytes {
                dm_platform::prepare_partial_file(&file, total, vol.fs_kind)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
            }

            let writer = DownloadWriterHandle::spawn(
                file,
                partial_path,
                spec.total_bytes,
                vol.fs_kind,
                vol.supports_motw,
                spec.write_buffer_bytes,
                self.artificial_write_delay,
            )?;

            debug!(
                download_id = %spec.download_id,
                fs = ?vol.fs_kind,
                budget_bytes = writer.budget_bytes(),
                "prepared coalesced positioned storage writer"
            );

            {
                let mut map = self
                    .writers
                    .lock()
                    .map_err(|_| StorageError::Io("storage writers lock poisoned".to_owned()))?;
                map.insert(spec.download_id.clone(), Arc::new(writer));
            }

            Ok(PreparedFileHandle {
                download_id: spec.download_id,
                dest: spec.dest,
            })
        })
    }

    fn write_chunk<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
        segment_id: u32,
        offset: u64,
        data: Bytes,
    ) -> BoxFuture<'a, Result<(), StorageError>> {
        Box::pin(async move {
            let writer = self.get_writer(&handle.download_id)?;
            writer.write_chunk(segment_id, offset, data).await
        })
    }

    fn flush_and_sync<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
    ) -> BoxFuture<'a, Result<Vec<VerifiedBlockCv>, StorageError>> {
        Box::pin(async move {
            let writer = self.get_writer(&handle.download_id)?;
            writer.flush_and_sync().await
        })
    }

    fn verify_block<'a>(
        &'a self,
        handle: &'a PreparedFileHandle,
        block_index: u64,
        expected_cv: [u8; 32],
    ) -> BoxFuture<'a, Result<bool, StorageError>> {
        Box::pin(async move {
            let writer = self.get_writer(&handle.download_id)?;
            writer.verify_block(block_index, expected_cv).await
        })
    }

    fn finalize<'a>(
        &'a self,
        handle: PreparedFileHandle,
        origin: &'a OriginInfo,
        overwrite_existing: bool,
    ) -> BoxFuture<'a, Result<FinalizedFile, StorageError>> {
        Box::pin(async move {
            self.finalize_with_checksum(handle, origin, None, overwrite_existing)
                .await
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use dm_core::sanitize::resolve_safe_dest;
    use dm_platform::OriginMetadata;
    use dm_protocol::v1::ChecksumAlgo;
    use tempfile::TempDir;

    use super::*;
    use crate::integrity::compute_file_digest_sync;
    use crate::merkle::MERKLE_BLOCK_SIZE;

    struct MockVolumeProber(VolumeInfo);
    impl VolumeProber for MockVolumeProber {
        fn probe_volume(&self, _dir: &Path) -> Result<VolumeInfo, PlatformError> {
            Ok(self.0.clone())
        }
    }

    struct FlakySharingRenameHooks {
        failures_remaining: AtomicU32,
        attempts: AtomicU32,
    }

    impl FinalizeHooks for FlakySharingRenameHooks {
        fn apply_motw(&self, _path: &Path, _meta: &OriginMetadata) -> Result<(), PlatformError> {
            Ok(())
        }

        fn rename_noreplace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError> {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            let prev = self.failures_remaining.load(Ordering::SeqCst);
            if prev > 0 {
                self.failures_remaining.fetch_sub(1, Ordering::SeqCst);
                return Err(PlatformError::Win32 {
                    code: 32, // ERROR_SHARING_VIOLATION
                    context: "simulated Defender scan lock",
                });
            }
            dm_platform::rename_noreplace(src, dst)
        }

        fn rename_replace(&self, src: &Path, dst: &Path) -> Result<(), PlatformError> {
            dm_platform::rename_replace(src, dst)
        }

        fn sync_parent_dir(&self, path: &Path) -> Result<(), PlatformError> {
            dm_platform::sync_parent_dir(path)
        }

        fn retry_backoff_ms(&self) -> &'static [u64] {
            &[5, 5, 10]
        }

        fn max_retry_duration(&self) -> Duration {
            Duration::from_secs(2)
        }
    }

    fn test_origin() -> OriginInfo {
        OriginInfo {
            host_url: "https://cdn.example.com/archive.zip?X-Amz-Signature=secret".to_owned(),
            referrer_url: Some("https://example.com/downloads".to_owned()),
            timestamp_secs: 1_797_619_200,
        }
    }

    #[tokio::test]
    async fn out_of_order_multi_segment_reassembly_respects_backpressure_and_matches_blake3() {
        let dir = TempDir::new().expect("tempdir");
        let total_len = 3 * MERKLE_BLOCK_SIZE + 12_345;
        let source: Vec<u8> = (0..total_len)
            .map(|i| u8::try_from((i.wrapping_mul(131).wrapping_add(7)) & 0xFF).unwrap_or(0))
            .collect();
        let expected_b3 = blake3::hash(&source).to_hex().to_string();

        // Tight 512 KiB buffer with throttled writer to prove backpressure cap.
        let budget = 512 * 1024;
        let storage = Arc::new(CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            Some(Duration::from_millis(2)),
        ));

        let dest = resolve_safe_dest(dir.path(), "multi.bin").expect("safe dest");
        let handle = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-multi".to_owned(),
                dest,
                total_bytes: Some(total_len as u64),
                write_buffer_bytes: budget,
                overwrite_existing: false,
            })
            .await
            .expect("prepare");

        // Feed 4 out-of-order concurrent worker tasks.
        let ranges: [(u32, usize, usize); 4] = [
            (3, 2 * MERKLE_BLOCK_SIZE, total_len),
            (1, MERKLE_BLOCK_SIZE, 2 * MERKLE_BLOCK_SIZE),
            (0, 0, MERKLE_BLOCK_SIZE / 2),
            (2, MERKLE_BLOCK_SIZE / 2, MERKLE_BLOCK_SIZE),
        ];

        let mut tasks = Vec::new();
        for (seg_id, start, end) in ranges {
            let st = Arc::clone(&storage);
            let h = handle.clone();
            let slice = Bytes::copy_from_slice(&source[start..end]);
            tasks.push(tokio::spawn(async move {
                let mut pos = 0usize;
                while pos < slice.len() {
                    let step = (slice.len() - pos).min(64 * 1024);
                    let chunk = slice.slice(pos..pos + step);
                    st.write_chunk(&h, seg_id, (start + pos) as u64, chunk)
                        .await
                        .expect("write_chunk");
                    pos += step;
                }
            }));
        }
        for t in tasks {
            t.await.expect("worker join");
        }

        let cvs = storage.flush_and_sync(&handle).await.expect("flush");
        assert_eq!(cvs.len(), 4);
        assert!(
            storage
                .verify_block(
                    &handle,
                    0,
                    cvs.iter()
                        .find(|c| c.block_index == 0)
                        .expect("b0")
                        .chaining_value
                )
                .await
                .expect("verify_block")
        );

        let finalized = storage
            .finalize(handle, &test_origin(), false)
            .await
            .expect("finalize");
        assert_eq!(finalized.total_bytes, total_len as u64);
        assert_eq!(finalized.blake3_hex, expected_b3);
        assert_eq!(
            fs::read(&finalized.final_path).expect("read finalized"),
            source
        );

        let peak = storage.peak_inflight_bytes("dl-multi").expect("peak");
        assert!(
            peak <= budget,
            "peak in-flight bytes {peak} exceeded configured budget {budget}"
        );
    }

    #[tokio::test]
    async fn partial_block_1_5_mib_only_emits_block_0_until_block_1_completes() {
        let dir = TempDir::new().expect("tempdir");
        let total = 2 * MERKLE_BLOCK_SIZE;
        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            None,
        );
        let dest = resolve_safe_dest(dir.path(), "partial.bin").expect("safe dest");
        let handle = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-partial".to_owned(),
                dest,
                total_bytes: Some(total as u64),
                write_buffer_bytes: 4 * 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare");

        // Write 1.5 MiB (Block 0 complete, Block 1 only half complete)
        let first_part = Bytes::from(vec![0x5Au8; MERKLE_BLOCK_SIZE + MERKLE_BLOCK_SIZE / 2]);
        storage
            .write_chunk(&handle, 0, 0, first_part)
            .await
            .expect("write 1.5 MiB");
        let emitted1 = storage.flush_and_sync(&handle).await.expect("flush 1");
        assert_eq!(emitted1.len(), 1);
        assert_eq!(emitted1[0].block_index, 0);

        // Write remaining 0.5 MiB completing Block 1
        let rest = Bytes::from(vec![0x5Au8; MERKLE_BLOCK_SIZE / 2]);
        storage
            .write_chunk(
                &handle,
                0,
                (MERKLE_BLOCK_SIZE + MERKLE_BLOCK_SIZE / 2) as u64,
                rest,
            )
            .await
            .expect("write rest");
        let emitted2 = storage.flush_and_sync(&handle).await.expect("flush 2");
        assert_eq!(emitted2.len(), 1);
        assert_eq!(emitted2[0].block_index, 1);

        let finalized = storage
            .finalize(handle, &test_origin(), false)
            .await
            .expect("finalize");
        assert_eq!(
            finalized.blake3_hex,
            blake3::hash(&vec![0x5Au8; total]).to_hex().as_str()
        );
    }

    #[tokio::test]
    async fn fat32_exceeding_4gib_fails_fast_before_creating_partial() {
        let dir = TempDir::new().expect("tempdir");
        let fat32 = VolumeInfo {
            fs_kind: FileSystemKind::Fat32,
            available_bytes: 100 * 1024 * 1024 * 1024,
            max_file_size: Some(FAT32_MAX_FILE_SIZE),
            supports_sparse_or_prealloc: false,
            supports_motw: false,
        };
        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(MockVolumeProber(fat32)),
            Arc::new(OsFinalizeHooks),
            0,
            None,
        );
        let dest = resolve_safe_dest(dir.path(), "huge.iso").expect("safe dest");
        let partial_path = dest.partial_path();
        let res = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-fat32".to_owned(),
                dest,
                total_bytes: Some(5 * 1024 * 1024 * 1024),
                write_buffer_bytes: 16 * 1024 * 1024,
                overwrite_existing: false,
            })
            .await;

        assert!(matches!(res, Err(StorageError::Fat32SizeLimit { .. })));
        assert!(!partial_path.exists());
    }

    #[tokio::test]
    async fn non_clobbering_finalize_preserves_existing_file_and_writes_collision_1() {
        let dir = TempDir::new().expect("tempdir");
        let existing = dir.path().join("archive.zip");
        fs::write(&existing, b"original-important-file").expect("write existing");

        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            None,
        );
        let dest = resolve_safe_dest(dir.path(), "archive.zip").expect("safe dest");
        let handle = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-collide".to_owned(),
                dest,
                total_bytes: Some(11),
                write_buffer_bytes: 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare");
        storage
            .write_chunk(&handle, 0, 0, Bytes::from_static(b"new-content"))
            .await
            .expect("write");

        let finalized = storage
            .finalize(handle, &test_origin(), false)
            .await
            .expect("finalize");
        assert!(finalized.final_path.ends_with("archive (1).zip"));
        assert_eq!(
            fs::read(&existing).expect("existing untouched"),
            b"original-important-file"
        );
        assert_eq!(
            fs::read(&finalized.final_path).expect("new file"),
            b"new-content"
        );
    }

    #[tokio::test]
    async fn windows_sharing_violation_retries_with_backoff_and_succeeds() {
        let dir = TempDir::new().expect("tempdir");
        let hooks = Arc::new(FlakySharingRenameHooks {
            failures_remaining: AtomicU32::new(3),
            attempts: AtomicU32::new(0),
        });
        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            hooks.clone(),
            0,
            None,
        );

        let dest = resolve_safe_dest(dir.path(), "defender.exe").expect("safe dest");
        let handle = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-retry".to_owned(),
                dest,
                total_bytes: Some(8),
                write_buffer_bytes: 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare");
        storage
            .write_chunk(&handle, 0, 0, Bytes::from_static(b"12345678"))
            .await
            .expect("write");

        let finalized = storage
            .finalize(handle, &test_origin(), false)
            .await
            .expect("finalize succeeds after 3 transient sharing-violation locks");
        assert_eq!(hooks.attempts.load(Ordering::SeqCst), 4);
        assert_eq!(fs::read(&finalized.final_path).expect("read"), b"12345678");
    }

    #[tokio::test]
    async fn finalize_with_optional_sha256_verifies_match_and_preserves_partial_on_mismatch() {
        let dir = TempDir::new().expect("tempdir");
        let payload = b"checksum-verified-bytes";

        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            None,
        );

        // 1. Mismatch case preserves `.ddpart`
        let dest_bad = resolve_safe_dest(dir.path(), "bad.bin").expect("dest bad");
        let partial_bad = dest_bad.partial_path();
        let h_bad = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-bad-sha".to_owned(),
                dest: dest_bad,
                total_bytes: Some(payload.len() as u64),
                write_buffer_bytes: 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare bad");
        storage
            .write_chunk(&h_bad, 0, 0, Bytes::from_static(payload))
            .await
            .expect("write bad");
        let bad_res = storage
            .finalize_with_checksum(
                h_bad,
                &test_origin(),
                Some(&ChecksumSpec {
                    algo: ChecksumAlgo::Sha256,
                    hex: "0".repeat(64),
                }),
                false,
            )
            .await;
        assert!(
            matches!(bad_res, Err(StorageError::ChecksumMismatch { .. })),
            "expected structured StorageError::ChecksumMismatch, got {bad_res:?}"
        );
        if let Err(err) = bad_res {
            assert_eq!(
                err.to_error_code(),
                dm_protocol::ErrorCode::LocalFileCorrupted
            );
            assert!(!err.is_retryable());
        }
        assert!(
            partial_bad.exists(),
            ".ddpart must remain preserved on checksum mismatch"
        );

        // 2. Matching SHA-256 succeeds
        let expected_sha256 =
            compute_file_digest_sync(&partial_bad, ChecksumAlgo::Sha256).expect("sha256");
        let dest_ok = resolve_safe_dest(dir.path(), "good.bin").expect("dest ok");
        let h_ok = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-good-sha".to_owned(),
                dest: dest_ok,
                total_bytes: Some(payload.len() as u64),
                write_buffer_bytes: 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare ok");
        storage
            .write_chunk(&h_ok, 0, 0, Bytes::from_static(payload))
            .await
            .expect("write ok");
        let ok_res = storage
            .finalize_with_checksum(
                h_ok,
                &test_origin(),
                Some(&ChecksumSpec {
                    algo: ChecksumAlgo::Sha256,
                    hex: expected_sha256,
                }),
                false,
            )
            .await
            .expect("finalize ok");
        assert_eq!(fs::read(&ok_res.final_path).expect("read ok"), payload);
    }

    #[tokio::test]
    async fn streaming_gap_disk_fallback_matches_blake3_for_1mib_and_2mib_files() {
        let dir = TempDir::new().expect("tempdir");
        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            None,
        );
        let kib_256 = 256 * 1024usize;
        let mib = 1024 * 1024usize;

        for (name, total_len) in [("gap-1mib.bin", mib), ("gap-2mib.bin", 2 * mib)] {
            let source: Vec<u8> = (0..total_len)
                .map(|i| u8::try_from((i.wrapping_mul(137) ^ (i >> 9) ^ 0x5A) & 0xFF).unwrap_or(0))
                .collect();
            let expected_hash = blake3::hash(&source).to_hex().to_string();
            let expected_b0_cv =
                crate::merkle::hash_block_chaining_value(0, &source[..mib]).expect("expected b0");

            let dest = resolve_safe_dest(dir.path(), name).expect("dest");
            let handle = storage
                .prepare(FileAllocationSpec {
                    download_id: format!("dl-{name}"),
                    dest,
                    total_bytes: Some(total_len as u64),
                    write_buffer_bytes: 2 * mib,
                    overwrite_existing: false,
                })
                .await
                .expect("prepare");

            // Force Streaming -> mid-block gap -> DiskFallback -> fill on Block 0!
            // 1. [0..256 KiB) -> enters Streaming
            storage
                .write_chunk(&handle, 0, 0, Bytes::copy_from_slice(&source[..kib_256]))
                .await
                .expect("write 0..256K");
            let _ = storage.flush_and_sync(&handle).await.expect("flush 1");

            // 2. [512 KiB..1 MiB) -> mid-block gap, switches to DiskFallback
            storage
                .write_chunk(
                    &handle,
                    1,
                    (2 * kib_256) as u64,
                    Bytes::copy_from_slice(&source[2 * kib_256..mib]),
                )
                .await
                .expect("write 512K..1M");
            let _ = storage.flush_and_sync(&handle).await.expect("flush 2");

            // 3. [256 KiB..512 KiB) -> fills gap, triggers exact DiskFallback hash
            storage
                .write_chunk(
                    &handle,
                    2,
                    kib_256 as u64,
                    Bytes::copy_from_slice(&source[kib_256..2 * kib_256]),
                )
                .await
                .expect("write 256K..512K");
            let cvs = storage.flush_and_sync(&handle).await.expect("flush 3");
            let b0 = cvs
                .iter()
                .find(|c| c.block_index == 0)
                .expect("block 0 cv emitted");
            assert_eq!(
                b0.chaining_value, expected_b0_cv,
                "{name}: Block 0 CV must match exact non-zero source bytes"
            );

            // For the 2 MiB file, write Block 1 normally.
            if total_len > mib {
                storage
                    .write_chunk(
                        &handle,
                        3,
                        mib as u64,
                        Bytes::copy_from_slice(&source[mib..total_len]),
                    )
                    .await
                    .expect("write block 1");
            }

            let finalized = storage
                .finalize(handle, &test_origin(), false)
                .await
                .expect("finalize");
            assert_eq!(
                finalized.blake3_hex, expected_hash,
                "{name}: finalized BLAKE3 must match reference bit-for-bit"
            );
        }
    }

    /// Bytes that differ everywhere, so that a part in the wrong place is seen.
    fn pattern(len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| u8::try_from((i ^ (i >> 9) ^ (i >> 17)) & 0xFF).expect("byte"))
            .collect()
    }

    async fn write(
        storage: &CoalescedPositionedStorage,
        handle: &PreparedFileHandle,
        source: &[u8],
        segment: u32,
        range: std::ops::Range<usize>,
    ) {
        for start in range.clone().step_by(100_000) {
            let end = (start + 100_000).min(range.end);
            let data = Bytes::copy_from_slice(&source[start..end]);
            storage
                .write_chunk(handle, segment, start as u64, data)
                .await
                .expect("write");
        }
    }

    struct Move {
        dir: TempDir,
        storage: CoalescedPositionedStorage,
        handle: PreparedFileHandle,
        source: Vec<u8>,
        other: SafeDestPath,
    }

    /// A download of `len` bytes with three parts of it on the disk, one of them with a gap.
    async fn begun(len: usize, delay: Option<Duration>) -> Move {
        let dir = TempDir::new().expect("tempdir");
        let storage = CoalescedPositionedStorage::with_test_hooks(
            Arc::new(OsVolumeProber),
            Arc::new(OsFinalizeHooks),
            0,
            delay,
        );
        let handle = storage
            .prepare(FileAllocationSpec {
                download_id: "dl-move".to_owned(),
                dest: resolve_safe_dest(&dir.path().join("first"), "a.bin").expect("dest"),
                total_bytes: Some(len as u64),
                write_buffer_bytes: 1024 * 1024,
                overwrite_existing: false,
            })
            .await
            .expect("prepare");
        let source = pattern(len);
        let quarter = len / 4;
        write(&storage, &handle, &source, 0, 0..quarter / 2).await;
        write(
            &storage,
            &handle,
            &source,
            1,
            quarter..quarter + quarter / 2,
        )
        .await;
        write(
            &storage,
            &handle,
            &source,
            2,
            3 * quarter..3 * quarter + 700_000,
        )
        .await;
        let other = resolve_safe_dest(&dir.path().join("second"), "b.bin").expect("dest");
        Move {
            dir,
            storage,
            handle,
            source,
            other,
        }
    }

    impl Move {
        async fn write_rest(&self) {
            let (len, quarter) = (self.source.len(), self.source.len() / 4);
            for (segment, range) in [
                (0, quarter / 2..quarter),
                (1, quarter + quarter / 2..3 * quarter),
                (2, 3 * quarter + 700_000..len),
            ] {
                write(&self.storage, &self.handle, &self.source, segment, range).await;
            }
        }

        async fn begin(&self) -> oneshot::Receiver<Result<(), StorageError>> {
            let total = Some(self.source.len() as u64);
            self.storage
                .begin_move(&self.handle, self.other.clone(), total)
                .await
                .expect("begin")
        }

        fn first(&self) -> PathBuf {
            self.dir.path().join("first").join("a.bin.ddpart")
        }

        async fn finish(self, partial: &Path) {
            let summary = self
                .storage
                .finish_writer_for_finalize(self.handle)
                .await
                .expect("finish");
            assert_eq!(summary.partial_path, partial);
            assert_eq!(
                summary.blake3_hex,
                blake3::hash(&self.source).to_hex().as_str()
            );
            assert!(fs::read(partial).expect("file") == self.source, "bytes");
        }
    }

    #[tokio::test]
    async fn a_running_download_moves_while_its_writes_go_on() {
        // Writes that take a while keep the queue full, so the copy gets no idle time.
        for delay in [None, Some(Duration::from_millis(3))] {
            let job = begun(24 * MERKLE_BLOCK_SIZE + 12_345, delay).await;
            let copied = job.begin().await;
            job.write_rest().await;
            copied.await.expect("answer").expect("copied");
            assert!(job.first().exists(), "nothing is decided yet");
            job.storage.flush_and_sync(&job.handle).await.expect("sync");
            job.storage
                .end_move(&job.handle, true)
                .await
                .expect("switch");
            assert!(!job.first().exists());
            let second = job.other.partial_path();
            job.finish(&second).await;
        }
    }

    #[tokio::test]
    async fn writes_after_the_switch_go_to_the_new_file_only() {
        let job = begun(8 * MERKLE_BLOCK_SIZE + 5, None).await;
        job.begin().await.await.expect("answer").expect("copied");
        job.storage.end_move(&job.handle, true).await.expect("keep");
        job.write_rest().await;
        assert!(!job.first().exists());
        let second = job.other.partial_path();
        job.finish(&second).await;
    }

    #[tokio::test]
    async fn a_move_that_is_given_up_leaves_the_first_file_whole() {
        let job = begun(8 * MERKLE_BLOCK_SIZE, None).await;
        let _copied = job.begin().await;
        job.write_rest().await;
        job.storage
            .end_move(&job.handle, false)
            .await
            .expect("give up");
        assert!(!job.other.partial_path().exists());
        let again = job.storage.end_move(&job.handle, true).await;
        assert!(again.is_err(), "there is nothing to keep");
        let first = job.first();
        job.finish(&first).await;
    }

    #[tokio::test]
    async fn a_pause_in_the_middle_of_a_move_keeps_the_first_file() {
        let job = begun(8 * MERKLE_BLOCK_SIZE, None).await;
        let copied = job.begin().await;
        let first = job.first();
        job.storage
            .close_for_pause(job.handle)
            .await
            .expect("pause");
        // It may have been whole already; either way only the first file is left.
        let _ = copied.await.expect("answer");
        assert!(first.exists());
        assert!(!job.other.partial_path().exists());
    }

    #[tokio::test]
    async fn a_place_that_cannot_be_used_changes_nothing() {
        let job = begun(4 * MERKLE_BLOCK_SIZE, None).await;
        // A file is where the folder should be.
        fs::write(job.dir.path().join("second"), b"x").expect("file");
        let refused = job
            .storage
            .begin_move(&job.handle, job.other.clone(), Some(1))
            .await;
        assert!(refused.is_err());
        job.write_rest().await;
        let first = job.first();
        job.finish(&first).await;
    }

    #[tokio::test]
    async fn a_download_that_goes_on_needs_room_for_the_rest_only() {
        let dir = TempDir::new().expect("tempdir");
        let total = 8 * MERKLE_BLOCK_SIZE;
        let tight = |free: usize| {
            CoalescedPositionedStorage::with_test_hooks(
                Arc::new(MockVolumeProber(VolumeInfo {
                    available_bytes: free as u64,
                    ..dm_platform::probe_volume(dir.path()).expect("probe")
                })),
                Arc::new(OsFinalizeHooks),
                0,
                None,
            )
        };
        let spec = || FileAllocationSpec {
            download_id: "dl-tight".to_owned(),
            dest: resolve_safe_dest(dir.path(), "tight.bin").expect("dest"),
            total_bytes: Some(total as u64),
            write_buffer_bytes: 1024 * 1024,
            overwrite_existing: false,
        };
        let storage = tight(total);
        let handle = storage.prepare(spec()).await.expect("prepare");
        let source = pattern(total);
        write(&storage, &handle, &source, 0, 0..6 * MERKLE_BLOCK_SIZE).await;
        storage.close_for_pause(handle).await.expect("pause");

        // Two of eight are missing, and there is room for three.
        let storage = tight(3 * MERKLE_BLOCK_SIZE);
        let handle = storage.prepare(spec()).await.expect("goes on");
        storage.close_for_pause(handle).await.expect("pause");
    }
}
