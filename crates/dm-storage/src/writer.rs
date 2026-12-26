use std::collections::BTreeMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use bytes::Bytes;
use dm_core::error::StorageError;
use dm_core::traits::VerifiedBlockCv;
use dm_platform::{FileSystemKind, read_at_offset, write_all_at_offset};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

use crate::merkle::{
    MERKLE_BLOCK_SIZE, MERKLE_BLOCK_SIZE_U64, finalize_block_hasher_cv, fold_chaining_values,
    hash_block_chaining_value, hash_single_block_file, new_block_hasher,
};

/// Permit granularity for bounded write-buffer backpressure (`64 KiB`).
pub const PERMIT_UNIT_BYTES: usize = 64 * 1024;

/// Default bounded per-download write-back buffer (`16 MiB`).
pub const DEFAULT_WRITE_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Hard maximum per-download write-back buffer (`32 MiB`).
pub const MAX_WRITE_BUFFER_BYTES: usize = 32 * 1024 * 1024;

/// Coalescing flush threshold per segment (`512 KiB`).
pub const COALESCE_FLUSH_THRESHOLD_BYTES: usize = 512 * 1024;

/// Summary returned when the dedicated writer thread closes and hands off `.ddpart`
/// for atomic finalization.
#[derive(Debug, Clone)]
pub struct CompletedWriterSummary {
    pub partial_path: PathBuf,
    pub total_bytes: u64,
    pub blake3_hex: String,
    pub fs_kind: FileSystemKind,
    pub supports_motw: bool,
    pub peak_inflight_bytes: usize,
}

/// The second file of a move, open and with its final size.
pub struct MoveTarget {
    pub file: File,
    pub partial_path: PathBuf,
    pub fs_kind: FileSystemKind,
    pub supports_motw: bool,
}

enum WriterCmd {
    Write {
        segment_id: u32,
        offset: u64,
        data: Bytes,
        permit: OwnedSemaphorePermit,
        byte_charge: usize,
    },
    FlushAndSync {
        reply: oneshot::Sender<Result<Vec<VerifiedBlockCv>, StorageError>>,
    },
    VerifyBlock {
        block_index: u64,
        expected_cv: [u8; 32],
        reply: oneshot::Sender<Result<bool, StorageError>>,
    },
    SeedCompletedBlocks {
        blocks: Vec<(u64, [u8; 32])>,
    },
    BeginMove {
        to: MoveTarget,
        copied: oneshot::Sender<Result<(), StorageError>>,
    },
    EndMove {
        keep: bool,
        reply: oneshot::Sender<Result<(), StorageError>>,
    },
    PauseAndClose {
        reply: oneshot::Sender<Result<Vec<VerifiedBlockCv>, StorageError>>,
    },
    FinishAndClose {
        reply: oneshot::Sender<Result<CompletedWriterSummary, StorageError>>,
    },
}

/// Handle to a single-owner dedicated OS writer thread for one active `.ddpart`.
pub struct DownloadWriterHandle {
    tx: mpsc::Sender<WriterCmd>,
    budget_sem: Arc<Semaphore>,
    budget_bytes: usize,
    inflight_bytes: Arc<AtomicUsize>,
    peak_inflight_bytes: Arc<AtomicUsize>,
    join: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for DownloadWriterHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadWriterHandle")
            .field("budget_bytes", &self.budget_bytes)
            .field(
                "inflight_bytes",
                &self.inflight_bytes.load(Ordering::Relaxed),
            )
            .field(
                "peak_inflight_bytes",
                &self.peak_inflight_bytes.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}

impl DownloadWriterHandle {
    /// Spawns a dedicated single-owner OS writer thread for `file`.
    ///
    /// `artificial_write_delay` is strictly for deterministic backpressure tests
    /// (`None` in production).
    pub fn spawn(
        file: File,
        partial_path: PathBuf,
        known_total_bytes: Option<u64>,
        fs_kind: FileSystemKind,
        supports_motw: bool,
        requested_buffer_bytes: usize,
        artificial_write_delay: Option<Duration>,
    ) -> Result<Self, StorageError> {
        let clamped_budget = if requested_buffer_bytes == 0 {
            DEFAULT_WRITE_BUFFER_BYTES
        } else {
            requested_buffer_bytes.clamp(PERMIT_UNIT_BYTES, MAX_WRITE_BUFFER_BYTES)
        };
        let total_permits = clamped_budget.div_ceil(PERMIT_UNIT_BYTES).max(1);
        let budget_bytes = total_permits * PERMIT_UNIT_BYTES;
        let budget_sem = Arc::new(Semaphore::new(total_permits));
        let inflight_bytes = Arc::new(AtomicUsize::new(0));
        let peak_inflight_bytes = Arc::new(AtomicUsize::new(0));

        let (tx, rx) = mpsc::channel::<WriterCmd>(256);

        let worker_inflight = Arc::clone(&inflight_bytes);
        let join = thread::Builder::new()
            .name("downdeck-disk-writer".to_owned())
            .spawn(move || {
                let mut state = WriterThreadState::new(
                    file,
                    partial_path,
                    known_total_bytes,
                    fs_kind,
                    supports_motw,
                    budget_bytes,
                    worker_inflight,
                    artificial_write_delay,
                );
                state.run(rx);
            })
            .map_err(|e| StorageError::Io(format!("failed to spawn disk writer thread: {e}")))?;

        Ok(Self {
            tx,
            budget_sem,
            budget_bytes: total_permits * PERMIT_UNIT_BYTES,
            inflight_bytes,
            peak_inflight_bytes,
            join: Some(join),
        })
    }

    pub fn peak_inflight_bytes(&self) -> usize {
        self.peak_inflight_bytes.load(Ordering::Acquire)
    }

    pub const fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// Acquires bounded backpressure permits (`64 KiB` units) before enqueuing
    /// `data` to the single-owner disk writer thread.
    pub async fn write_chunk(
        &self,
        segment_id: u32,
        offset: u64,
        data: Bytes,
    ) -> Result<(), StorageError> {
        if data.is_empty() {
            return Ok(());
        }

        // Split oversized chunks cleanly so a single chunk never deadlocks
        // against a smaller test budget.
        let mut cur_offset = offset;
        let mut remaining = data;
        while !remaining.is_empty() {
            let max_slice = self.budget_bytes.min(MERKLE_BLOCK_SIZE);
            let take = remaining.len().min(max_slice);
            let piece = remaining.split_to(take);
            let permits_needed =
                u32::try_from(piece.len().div_ceil(PERMIT_UNIT_BYTES).max(1)).unwrap_or(u32::MAX);

            let permit = Arc::clone(&self.budget_sem)
                .acquire_many_owned(permits_needed)
                .await
                .map_err(|_| StorageError::Io("disk writer semaphore closed".to_owned()))?;

            let byte_charge = piece.len();
            let now_inflight =
                self.inflight_bytes.fetch_add(byte_charge, Ordering::AcqRel) + byte_charge;
            self.peak_inflight_bytes
                .fetch_max(now_inflight, Ordering::AcqRel);

            let send_res = self
                .tx
                .send(WriterCmd::Write {
                    segment_id,
                    offset: cur_offset,
                    data: piece,
                    permit,
                    byte_charge,
                })
                .await;
            if send_res.is_err() {
                self.inflight_bytes.fetch_sub(byte_charge, Ordering::AcqRel);
                return Err(StorageError::Io("disk writer thread terminated".to_owned()));
            }
            cur_offset = cur_offset.saturating_add(take as u64);
        }

        Ok(())
    }

    /// Flushes all buffered coalesced spans, calls `file.sync_data()`, and
    /// returns ONLY newly completed `1 MiB` (plus final EOF) verified block CVs.
    pub async fn flush_and_sync(&self) -> Result<Vec<VerifiedBlockCv>, StorageError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(WriterCmd::FlushAndSync { reply: reply_tx })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| StorageError::Io("disk writer dropped FlushAndSync reply".to_owned()))?
    }

    /// Reads `block_index` from `.ddpart` and verifies its `blake3::hazmat`
    /// chaining value (or single-block root hash when total file `<= 1 MiB`).
    pub async fn verify_block(
        &self,
        block_index: u64,
        expected_cv: [u8; 32],
    ) -> Result<bool, StorageError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(WriterCmd::VerifyBlock {
                block_index,
                expected_cv,
                reply: reply_tx,
            })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| StorageError::Io("disk writer dropped VerifyBlock reply".to_owned()))?
    }

    /// Seeds already-verified `1 MiB` block chaining values loaded from SQLite
    /// when resuming an existing `.ddpart` file.
    pub async fn seed_completed_blocks(
        &self,
        blocks: Vec<(u64, [u8; 32])>,
    ) -> Result<(), StorageError> {
        if blocks.is_empty() {
            return Ok(());
        }
        self.tx
            .send(WriterCmd::SeedCompletedBlocks { blocks })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))
    }

    /// Copies what is written so far to a second file. Later writes go to both files, so the
    /// connections stay open and neither file ever misses anything. The receiver says when the
    /// second file is whole; after that, [`Self::end_move`] decides which one stays.
    pub async fn begin_move(
        &self,
        to: MoveTarget,
    ) -> Result<oneshot::Receiver<Result<(), StorageError>>, StorageError> {
        let (copied, answer) = oneshot::channel();
        self.tx
            .send(WriterCmd::BeginMove { to, copied })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;
        Ok(answer)
    }

    /// Goes on with the second file alone (`keep`) or with the first one, and deletes the other.
    /// An error with `keep` means that the second file is gone and the first one is still used.
    pub async fn end_move(&self, keep: bool) -> Result<(), StorageError> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(WriterCmd::EndMove { keep, reply })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;
        answer
            .await
            .map_err(|_| StorageError::Io("disk writer dropped EndMove reply".to_owned()))?
    }

    /// Flushes and `sync_data()`s all buffered writes, returns newly completed
    /// `1 MiB`-aligned block CVs, and closes the OS file handle cleanly for pause/cancel.
    pub async fn pause_and_close(mut self) -> Result<Vec<VerifiedBlockCv>, StorageError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(WriterCmd::PauseAndClose { reply: reply_tx })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;

        let cvs = reply_rx.await.map_err(|_| {
            StorageError::Io("disk writer dropped PauseAndClose reply".to_owned())
        })??;

        if let Some(join) = self.join.take() {
            let _ = tokio::task::spawn_blocking(move || join.join()).await;
        }
        Ok(cvs)
    }

    /// Flushes remaining writes, syncs data, folds the exact standard BLAKE3
    /// digest in RAM (`< 1 ms`), clears NTFS sparse attribute best-effort, and
    /// closes the OS file handle cleanly so rename can proceed without lock conflicts.
    pub async fn finish_and_close(mut self) -> Result<CompletedWriterSummary, StorageError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(WriterCmd::FinishAndClose { reply: reply_tx })
            .await
            .map_err(|_| StorageError::Io("disk writer channel closed".to_owned()))?;

        let mut summary = reply_rx.await.map_err(|_| {
            StorageError::Io("disk writer dropped FinishAndClose reply".to_owned())
        })??;
        summary.peak_inflight_bytes = self.peak_inflight_bytes();

        if let Some(join) = self.join.take() {
            let _ = tokio::task::spawn_blocking(move || join.join()).await;
        }
        Ok(summary)
    }
}

struct SegmentCoalescer {
    start_offset: u64,
    next_offset: u64,
    buf: Vec<u8>,
    permits: Vec<(OwnedSemaphorePermit, usize)>,
}

impl SegmentCoalescer {
    fn new(offset: u64) -> Self {
        Self {
            start_offset: offset,
            next_offset: offset,
            buf: Vec::with_capacity(COALESCE_FLUSH_THRESHOLD_BYTES),
            permits: Vec::new(),
        }
    }
}

enum InRamBlockState {
    /// Zero-copy streaming BLAKE3 hasher for contiguous writes starting at offset 0.
    Streaming {
        hasher: Box<blake3::Hasher>,
        next_rel: u32,
    },
    /// Bounded RAM buffer fallback used ONLY when writes start non-zero within a
    /// `1 MiB` block (never zero-filled over previously streamed bytes).
    Sparse {
        buf: Vec<u8>,
        coverage: Vec<(u32, u32)>,
    },
    /// Zero-allocation disk-fallback coverage tracker used when a `Streaming`
    /// block encounters a mid-block gap (`rel_start > next_rel`). Once
    /// `coverage == [(0, exp)]`, hashes the complete block directly from disk.
    DiskFallback { coverage: Vec<(u32, u32)> },
}

/// While it exists, every write goes to both files.
struct Moving {
    to: MoveTarget,
    /// Parts of the first file that the second one still lacks, the next one at the end.
    left: Vec<(u64, u64)>,
    /// Who waits for the copy. `None`: the copy is whole and was reported.
    copied: Option<oneshot::Sender<Result<(), StorageError>>>,
    /// Bytes received since the last part was copied.
    received: usize,
}

struct WriterThreadState {
    file: Option<File>,
    partial_path: PathBuf,
    known_total_bytes: Option<u64>,
    max_written_end: u64,
    fs_kind: FileSystemKind,
    supports_motw: bool,
    global_flush_watermark: usize,
    inflight_bytes: Arc<AtomicUsize>,
    artificial_write_delay: Option<Duration>,
    coalescers: BTreeMap<u32, SegmentCoalescer>,
    block_states: BTreeMap<u64, InRamBlockState>,
    single_block_root: Option<blake3::Hash>,
    completed_cvs: BTreeMap<u64, [u8; 32]>,
    unemitted_cvs: Vec<VerifiedBlockCv>,
    fatal_err: Option<StorageError>,
    moving: Option<Moving>,
}

impl WriterThreadState {
    #[allow(clippy::too_many_arguments)]
    fn new(
        file: File,
        partial_path: PathBuf,
        known_total_bytes: Option<u64>,
        fs_kind: FileSystemKind,
        supports_motw: bool,
        budget_bytes: usize,
        inflight_bytes: Arc<AtomicUsize>,
        artificial_write_delay: Option<Duration>,
    ) -> Self {
        Self {
            file: Some(file),
            partial_path,
            known_total_bytes,
            max_written_end: 0,
            fs_kind,
            supports_motw,
            global_flush_watermark: (budget_bytes / 2).max(PERMIT_UNIT_BYTES),
            inflight_bytes,
            artificial_write_delay,
            coalescers: BTreeMap::new(),
            block_states: BTreeMap::new(),
            single_block_root: None,
            completed_cvs: BTreeMap::new(),
            unemitted_cvs: Vec::new(),
            fatal_err: None,
            moving: None,
        }
    }

    /// The next command. While there is none, a move goes on.
    fn next_command(&mut self, rx: &mut mpsc::Receiver<WriterCmd>) -> Option<WriterCmd> {
        while self.moving.as_ref().is_some_and(|m| m.copied.is_some()) {
            match rx.try_recv() {
                Ok(cmd) => return Some(cmd),
                Err(mpsc::error::TryRecvError::Disconnected) => return None,
                Err(mpsc::error::TryRecvError::Empty) => self.copy_part(),
            }
        }
        rx.blocking_recv()
    }

    fn run(&mut self, mut rx: mpsc::Receiver<WriterCmd>) {
        while let Some(cmd) = self.next_command(&mut rx) {
            match cmd {
                WriterCmd::Write {
                    segment_id,
                    offset,
                    data,
                    permit,
                    byte_charge,
                } => {
                    if self.fatal_err.is_some() {
                        self.inflight_bytes.fetch_sub(byte_charge, Ordering::AcqRel);
                        drop(permit);
                        continue;
                    }
                    if let Err(err) =
                        self.handle_write(segment_id, offset, &data, permit, byte_charge)
                    {
                        self.fatal_err = Some(err);
                    }
                    self.copy_after_write(byte_charge);
                }
                WriterCmd::BeginMove { to, copied } => self.handle_begin_move(to, copied),
                WriterCmd::EndMove { keep, reply } => {
                    let _ = reply.send(self.handle_end_move(keep));
                }
                WriterCmd::FlushAndSync { reply } => {
                    let res = self.handle_flush_and_sync();
                    let _ = reply.send(res);
                }
                WriterCmd::VerifyBlock {
                    block_index,
                    expected_cv,
                    reply,
                } => {
                    let res = self.handle_verify_block(block_index, expected_cv);
                    let _ = reply.send(res);
                }
                WriterCmd::SeedCompletedBlocks { blocks } => {
                    for (block_idx, cv) in blocks {
                        self.completed_cvs.entry(block_idx).or_insert(cv);
                        let end = block_idx
                            .saturating_add(1)
                            .saturating_mul(MERKLE_BLOCK_SIZE_U64);
                        if let Some(total) = self.known_total_bytes {
                            self.max_written_end = self.max_written_end.max(end.min(total));
                        } else {
                            self.max_written_end = self.max_written_end.max(end);
                        }
                    }
                }
                WriterCmd::PauseAndClose { reply } => {
                    self.give_up_move(&closed_during_move());
                    let res = self.handle_flush_and_sync();
                    let _ = self.file.take();
                    let _ = reply.send(res);
                    break;
                }
                WriterCmd::FinishAndClose { reply } => {
                    self.give_up_move(&closed_during_move());
                    let res = self.handle_finish_and_close();
                    let _ = reply.send(res);
                    break;
                }
            }
        }
        // The daemon ends in the middle of a move: the first file is the one it knows.
        self.give_up_move(&closed_during_move());
    }

    /// What the first file holds, in the order of the file.
    fn written_parts(&self) -> Vec<(u64, u64)> {
        let whole = self.completed_cvs.keys().filter_map(|&index| {
            let len = self.expected_block_len(index, true)?;
            Some((index, vec![(0, u32::try_from(len).ok()?)]))
        });
        let begun = self.block_states.iter().map(|(&index, state)| {
            let parts = match state {
                InRamBlockState::Streaming { next_rel, .. } => vec![(0, *next_rel)],
                InRamBlockState::Sparse { coverage, .. }
                | InRamBlockState::DiskFallback { coverage } => coverage.clone(),
            };
            (index, parts)
        });
        let mut all: Vec<(u64, u64)> = whole
            .chain(begun)
            .flat_map(|(index, parts)| {
                let base = index * MERKLE_BLOCK_SIZE_U64;
                parts
                    .into_iter()
                    .map(move |(start, end)| (base + u64::from(start), base + u64::from(end)))
            })
            .filter(|(start, end)| start < end)
            .collect();
        all.sort_unstable();
        all
    }

    fn handle_begin_move(
        &mut self,
        to: MoveTarget,
        copied: oneshot::Sender<Result<(), StorageError>>,
    ) {
        self.give_up_move(&StorageError::Io("another move has begun".to_owned()));
        let mut left = self.written_parts();
        left.reverse();
        self.moving = Some(Moving {
            to,
            left,
            copied: Some(copied),
            received: 0,
        });
    }

    /// Under a steady stream of writes there is no idle time. Copying twice as much as arrives
    /// makes sure that the move ends.
    fn copy_after_write(&mut self, received: usize) {
        let Some(moving) = &mut self.moving else {
            return;
        };
        moving.received += received;
        if moving.copied.is_some() && moving.received >= MERKLE_BLOCK_SIZE / 2 {
            moving.received = 0;
            self.copy_part();
        }
    }

    /// Copies up to 1 MiB, and reports the end of the copy.
    fn copy_part(&mut self) {
        let (Some(moving), Some(file)) = (&mut self.moving, &self.file) else {
            return;
        };
        let copy = |moving: &mut Moving| -> std::io::Result<()> {
            if let Some((start, end)) = moving.left.pop() {
                let part = (end - start).min(MERKLE_BLOCK_SIZE_U64);
                let mut buf = vec![0u8; usize::try_from(part).unwrap_or(MERKLE_BLOCK_SIZE)];
                if read_at_offset(file, start, &mut buf)? != buf.len() {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                write_all_at_offset(&moving.to.file, start, &buf)?;
                if start + part < end {
                    moving.left.push((start + part, end));
                }
            }
            if moving.left.is_empty() {
                moving.to.file.sync_data()?;
                if let Some(copied) = moving.copied.take() {
                    let _ = copied.send(Ok(()));
                }
            }
            Ok(())
        };
        if let Err(error) = copy(moving) {
            self.give_up_move(&StorageError::Io(error.to_string()));
        }
    }

    fn handle_end_move(&mut self, keep: bool) -> Result<(), StorageError> {
        if !keep {
            self.give_up_move(&closed_during_move());
            return Ok(());
        }
        if let Some(error) = &self.fatal_err {
            let error = error.clone();
            self.give_up_move(&error);
            return Err(error);
        }
        let Some(moving) = self.moving.take_if(|moving| moving.copied.is_none()) else {
            self.give_up_move(&closed_during_move());
            return Err(StorageError::Io("the copy is not whole".to_owned()));
        };
        self.fs_kind = moving.to.fs_kind;
        self.supports_motw = moving.to.supports_motw;
        drop(self.file.replace(moving.to.file));
        let first = std::mem::replace(&mut self.partial_path, moving.to.partial_path);
        if let Err(error) = std::fs::remove_file(&first) {
            tracing::warn!(%error, "the first copy of a moved download could not be removed");
        }
        Ok(())
    }

    /// Back to the first file alone, which has everything.
    fn give_up_move(&mut self, why: &StorageError) {
        let Some(moving) = self.moving.take() else {
            return;
        };
        let MoveTarget {
            file, partial_path, ..
        } = moving.to;
        drop(file);
        let _ = std::fs::remove_file(partial_path);
        if let Some(copied) = moving.copied {
            let _ = copied.send(Err(why.clone()));
        }
    }

    fn handle_write(
        &mut self,
        segment_id: u32,
        offset: u64,
        data: &[u8],
        permit: OwnedSemaphorePermit,
        byte_charge: usize,
    ) -> Result<(), StorageError> {
        let needs_flush_before = self
            .coalescers
            .get(&segment_id)
            .is_some_and(|c| !c.buf.is_empty() && c.next_offset != offset);

        if needs_flush_before {
            self.flush_segment(segment_id)?;
        }

        let entry = self
            .coalescers
            .entry(segment_id)
            .or_insert_with(|| SegmentCoalescer::new(offset));
        if entry.buf.is_empty() {
            entry.start_offset = offset;
            entry.next_offset = offset;
        }
        entry.buf.extend_from_slice(data);
        entry.next_offset = entry.next_offset.saturating_add(data.len() as u64);
        entry.permits.push((permit, byte_charge));

        let should_flush = entry.buf.len() >= COALESCE_FLUSH_THRESHOLD_BYTES
            || (entry.start_offset / MERKLE_BLOCK_SIZE_U64)
                != (entry.next_offset.saturating_sub(1) / MERKLE_BLOCK_SIZE_U64);

        if should_flush {
            self.flush_segment(segment_id)?;
        }

        // Prevent multi-segment semaphore deadlock: whenever aggregate bytes
        // parked across all segment coalescers reach half the per-download
        // write-buffer budget, flush the largest coalescer immediately so
        // permits always return to waiting workers.
        while self.total_coalesced_bytes() >= self.global_flush_watermark {
            let largest_id = self
                .coalescers
                .iter()
                .max_by_key(|(_, c)| c.buf.len())
                .map(|(&id, _)| id);
            match largest_id {
                Some(id) => self.flush_segment(id)?,
                None => break,
            }
        }
        Ok(())
    }

    fn total_coalesced_bytes(&self) -> usize {
        self.coalescers.values().map(|c| c.buf.len()).sum()
    }

    fn flush_segment(&mut self, segment_id: u32) -> Result<(), StorageError> {
        let Some(mut coalescer) = self.coalescers.remove(&segment_id) else {
            return Ok(());
        };
        if coalescer.buf.is_empty() {
            self.release_permits(&mut coalescer.permits);
            return Ok(());
        }

        let res = (|| -> Result<(), StorageError> {
            if let Some(delay) = self.artificial_write_delay {
                thread::sleep(delay);
            }
            let file = self
                .file
                .as_ref()
                .ok_or_else(|| StorageError::Io("writer file handle already closed".to_owned()))?;
            write_all_at_offset(file, coalescer.start_offset, &coalescer.buf).map_err(|e| {
                let is_disk_full = e.kind() == std::io::ErrorKind::StorageFull
                    || matches!(e.raw_os_error(), Some(28 | 112));
                if is_disk_full {
                    StorageError::InsufficientDiskSpace {
                        needed: coalescer.buf.len() as u64,
                        available: 0,
                    }
                } else {
                    StorageError::Io(e.to_string())
                }
            })?;
            let second = self.moving.as_ref().map(|moving| {
                write_all_at_offset(&moving.to.file, coalescer.start_offset, &coalescer.buf)
            });
            if let Some(Err(error)) = second {
                self.give_up_move(&StorageError::Io(error.to_string()));
            }

            let write_end = coalescer
                .start_offset
                .saturating_add(coalescer.buf.len() as u64);
            self.max_written_end = self.max_written_end.max(write_end);
            self.record_in_ram_bytes_and_hash_completed_blocks(
                coalescer.start_offset,
                &coalescer.buf,
            )?;
            Ok(())
        })();

        // Always release backpressure permits even on write error so callers never deadlock.
        self.release_permits(&mut coalescer.permits);
        res
    }

    fn flush_all_segments(&mut self) -> Result<(), StorageError> {
        let seg_ids: Vec<u32> = self.coalescers.keys().copied().collect();
        for seg_id in seg_ids {
            self.flush_segment(seg_id)?;
        }
        Ok(())
    }

    fn release_permits(&self, permits: &mut Vec<(OwnedSemaphorePermit, usize)>) {
        for (permit, charged) in permits.drain(..) {
            self.inflight_bytes.fetch_sub(charged, Ordering::AcqRel);
            drop(permit);
        }
    }

    fn expected_block_len(&self, block_index: u64, final_eof_known: bool) -> Option<usize> {
        let total = if let Some(t) = self.known_total_bytes {
            Some(t)
        } else if final_eof_known {
            Some(self.max_written_end)
        } else {
            None
        };

        if let Some(t) = total {
            let block_start = block_index.checked_mul(MERKLE_BLOCK_SIZE_U64)?;
            if block_start >= t {
                return None;
            }
            let rem = t - block_start;
            usize::try_from(rem.min(MERKLE_BLOCK_SIZE_U64)).ok()
        } else {
            // While total length is unknown, only complete full 1 MiB blocks qualify.
            Some(MERKLE_BLOCK_SIZE)
        }
    }

    /// Feeds flushed write bytes directly into per-block in-RAM BLAKE3 state
    /// (`Streaming` zero-copy fast path for contiguous aligned writes, `Sparse`
    /// RAM fallback ONLY for rare non-contiguous mid-block writes) so active
    /// downloads perform **zero** disk read-backs to compute `blake3_cv`.
    #[allow(clippy::too_many_lines)]
    fn record_in_ram_bytes_and_hash_completed_blocks(
        &mut self,
        start: u64,
        data: &[u8],
    ) -> Result<(), StorageError> {
        let mut cursor = start;
        let end = start.saturating_add(data.len() as u64);
        let mut slice_off = 0usize;

        while cursor < end {
            let block_idx = cursor / MERKLE_BLOCK_SIZE_U64;
            let block_base = block_idx * MERKLE_BLOCK_SIZE_U64;
            let rel_start = u32::try_from(cursor - block_base).unwrap_or(0);
            let block_limit = (block_base + MERKLE_BLOCK_SIZE_U64).min(end);
            let rel_end = u32::try_from(block_limit - block_base).unwrap_or(0);
            let chunk_len = usize::try_from(block_limit - cursor).unwrap_or(0);
            let chunk = &data[slice_off..slice_off + chunk_len];
            slice_off += chunk_len;

            if self.completed_cvs.contains_key(&block_idx) {
                cursor = block_limit;
                continue;
            }

            let expected_len = self.expected_block_len(block_idx, false);
            let entry = match self.block_states.remove(&block_idx) {
                Some(state) => state,
                None if rel_start == 0 => InRamBlockState::Streaming {
                    hasher: Box::new(new_block_hasher(block_idx)?),
                    next_rel: 0,
                },
                None => InRamBlockState::Sparse {
                    buf: vec![0u8; MERKLE_BLOCK_SIZE],
                    coverage: Vec::new(),
                },
            };

            let is_single_block_file = self
                .known_total_bytes
                .is_some_and(|t| t <= MERKLE_BLOCK_SIZE_U64)
                && block_idx == 0;

            let updated = match entry {
                InRamBlockState::Streaming {
                    mut hasher,
                    next_rel,
                } => {
                    if rel_start <= next_rel {
                        if rel_end > next_rel {
                            let skip = usize::try_from(next_rel - rel_start).unwrap_or(0);
                            hasher.update(&chunk[skip..]);
                            InRamBlockState::Streaming {
                                hasher,
                                next_rel: rel_end,
                            }
                        } else {
                            InRamBlockState::Streaming { hasher, next_rel }
                        }
                    } else {
                        // Mid-block gap after streamed prefix: switch cleanly to
                        // zero-allocation `DiskFallback` coverage tracking (NEVER
                        // allocate a zero-filled `buf` claiming `(0, next_rel)`!).
                        let mut coverage = Vec::new();
                        insert_merged_interval(&mut coverage, (0, next_rel));
                        insert_merged_interval(&mut coverage, (rel_start, rel_end));
                        InRamBlockState::DiskFallback { coverage }
                    }
                }
                InRamBlockState::Sparse {
                    mut buf,
                    mut coverage,
                } => {
                    let rs = usize::try_from(rel_start).unwrap_or(0);
                    let re = usize::try_from(rel_end).unwrap_or(0);
                    if re <= buf.len() {
                        buf[rs..re].copy_from_slice(chunk);
                    }
                    insert_merged_interval(&mut coverage, (rel_start, rel_end));
                    InRamBlockState::Sparse { buf, coverage }
                }
                InRamBlockState::DiskFallback { mut coverage } => {
                    insert_merged_interval(&mut coverage, (rel_start, rel_end));
                    InRamBlockState::DiskFallback { coverage }
                }
            };

            let completed_cv = match (&updated, expected_len) {
                (InRamBlockState::Streaming { hasher, next_rel }, Some(exp))
                    if usize::try_from(*next_rel).unwrap_or(0) == exp =>
                {
                    if is_single_block_file {
                        self.single_block_root = Some(hasher.finalize());
                    }
                    Some(finalize_block_hasher_cv(hasher))
                }
                (InRamBlockState::Sparse { buf, coverage }, Some(exp)) => {
                    let expected_u32 = u32::try_from(exp).unwrap_or(0);
                    if coverage.len() == 1 && coverage[0] == (0, expected_u32) {
                        if is_single_block_file {
                            self.single_block_root = Some(hash_single_block_file(&buf[..exp])?);
                        }
                        Some(hash_block_chaining_value(block_idx, &buf[..exp])?)
                    } else {
                        None
                    }
                }
                (InRamBlockState::DiskFallback { coverage }, Some(exp)) => {
                    let expected_u32 = u32::try_from(exp).unwrap_or(0);
                    if coverage.len() == 1 && coverage[0] == (0, expected_u32) {
                        self.hash_block_from_disk_fallback(block_idx, exp, is_single_block_file)?;
                        cursor = block_limit;
                        continue;
                    }
                    None
                }
                _ => None,
            };

            if let Some(cv) = completed_cv {
                self.completed_cvs.insert(block_idx, cv);
                self.unemitted_cvs.push(VerifiedBlockCv {
                    block_index: block_idx,
                    chaining_value: cv,
                });
            } else {
                self.block_states.insert(block_idx, updated);
            }

            cursor = block_limit;
        }
        Ok(())
    }

    fn hash_block_from_disk_fallback(
        &mut self,
        block_index: u64,
        block_len: usize,
        is_single_block_file: bool,
    ) -> Result<(), StorageError> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| StorageError::Io("writer file handle closed".to_owned()))?;
        let mut buf = vec![0u8; block_len];
        let offset = block_index * MERKLE_BLOCK_SIZE_U64;
        let n =
            read_at_offset(file, offset, &mut buf).map_err(|e| StorageError::Io(e.to_string()))?;
        if n != block_len {
            return Err(StorageError::Io(format!(
                "short read verifying block {block_index}: expected {block_len}, got {n}"
            )));
        }

        if is_single_block_file {
            self.single_block_root = Some(hash_single_block_file(&buf)?);
        }
        let cv = hash_block_chaining_value(block_index, &buf)?;
        self.completed_cvs.insert(block_index, cv);
        self.unemitted_cvs.push(VerifiedBlockCv {
            block_index,
            chaining_value: cv,
        });
        Ok(())
    }

    fn handle_flush_and_sync(&mut self) -> Result<Vec<VerifiedBlockCv>, StorageError> {
        if let Some(ref err) = self.fatal_err {
            return Err(err.clone());
        }
        self.flush_all_segments()?;
        if let Some(ref file) = self.file {
            file.sync_data()
                .map_err(|e| StorageError::Io(e.to_string()))?;
        }
        // From here on the database may already name the second file.
        if let Some(moving) = self.moving.as_ref().filter(|m| m.copied.is_none())
            && let Err(error) = moving.to.file.sync_data()
        {
            self.give_up_move(&StorageError::Io(error.to_string()));
        }
        Ok(std::mem::take(&mut self.unemitted_cvs))
    }

    fn handle_verify_block(
        &mut self,
        block_index: u64,
        expected_cv: [u8; 32],
    ) -> Result<bool, StorageError> {
        if let Some(ref err) = self.fatal_err {
            return Err(err.clone());
        }
        self.flush_all_segments()?;

        let expected_len = self
            .expected_block_len(block_index, true)
            .ok_or(StorageError::CorruptedBlock { block_index })?;
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| StorageError::Io("writer file handle closed".to_owned()))?;
        let mut buf = vec![0u8; expected_len];
        let n = read_at_offset(file, block_index * MERKLE_BLOCK_SIZE_U64, &mut buf)
            .map_err(|e| StorageError::Io(e.to_string()))?;
        if n != expected_len {
            return Ok(false);
        }
        let actual = hash_block_chaining_value(block_index, &buf)?;
        Ok(actual == expected_cv)
    }

    #[allow(clippy::too_many_lines)]
    fn handle_finish_and_close(&mut self) -> Result<CompletedWriterSummary, StorageError> {
        if let Some(ref err) = self.fatal_err {
            return Err(err.clone());
        }
        self.flush_all_segments()?;

        let total_bytes = self.known_total_bytes.unwrap_or(self.max_written_end);

        // Finalize any trailing unknown-length partial EOF block directly from RAM state.
        if total_bytes > 0 {
            let last_block_idx = (total_bytes - 1) / MERKLE_BLOCK_SIZE_U64;
            if let Some(last_len) = self.expected_block_len(last_block_idx, true)
                && !self.completed_cvs.contains_key(&last_block_idx)
            {
                match self.block_states.remove(&last_block_idx) {
                    Some(InRamBlockState::Streaming { hasher, next_rel })
                        if usize::try_from(next_rel).unwrap_or(0) == last_len =>
                    {
                        if total_bytes <= MERKLE_BLOCK_SIZE_U64 && last_block_idx == 0 {
                            self.single_block_root = Some(hasher.finalize());
                        }
                        let cv = finalize_block_hasher_cv(&hasher);
                        self.completed_cvs.insert(last_block_idx, cv);
                        self.unemitted_cvs.push(VerifiedBlockCv {
                            block_index: last_block_idx,
                            chaining_value: cv,
                        });
                    }
                    Some(InRamBlockState::Sparse { buf, coverage }) => {
                        let expected_u32 = u32::try_from(last_len).unwrap_or(0);
                        if coverage.len() == 1 && coverage[0] == (0, expected_u32) {
                            if total_bytes <= MERKLE_BLOCK_SIZE_U64 && last_block_idx == 0 {
                                self.single_block_root =
                                    Some(hash_single_block_file(&buf[..last_len])?);
                            }
                            let cv = hash_block_chaining_value(last_block_idx, &buf[..last_len])?;
                            self.completed_cvs.insert(last_block_idx, cv);
                            self.unemitted_cvs.push(VerifiedBlockCv {
                                block_index: last_block_idx,
                                chaining_value: cv,
                            });
                        } else {
                            self.hash_block_from_disk_fallback(
                                last_block_idx,
                                last_len,
                                total_bytes <= MERKLE_BLOCK_SIZE_U64 && last_block_idx == 0,
                            )?;
                        }
                    }
                    _ => {
                        self.hash_block_from_disk_fallback(
                            last_block_idx,
                            last_len,
                            total_bytes <= MERKLE_BLOCK_SIZE_U64 && last_block_idx == 0,
                        )?;
                    }
                }
            }
        }

        let file = self
            .file
            .as_ref()
            .ok_or_else(|| StorageError::Io("writer file handle already closed".to_owned()))?;

        let blake3_hash = if total_bytes == 0 {
            hash_single_block_file(&[])?
        } else if total_bytes <= MERKLE_BLOCK_SIZE_U64 {
            // Single-block file (<= 1 MiB): MUST use standard root `blake3::Hasher::finalize()`
            // (setting the BLAKE3 `ROOT` domain flag), never `finalize_non_root()`.
            if let Some(root) = self.single_block_root {
                root
            } else {
                let len_usize = usize::try_from(total_bytes)
                    .map_err(|_| StorageError::Io("small file len overflow".to_owned()))?;
                let mut buf = vec![0u8; len_usize];
                let n = read_at_offset(file, 0, &mut buf)
                    .map_err(|e| StorageError::Io(e.to_string()))?;
                if n != len_usize {
                    return Err(StorageError::Io(format!(
                        "incomplete single-block file: expected {len_usize}, got {n}"
                    )));
                }
                hash_single_block_file(&buf)?
            }
        } else {
            let num_blocks = total_bytes.div_ceil(MERKLE_BLOCK_SIZE_U64);
            let mut ordered_cvs = Vec::with_capacity(
                usize::try_from(num_blocks)
                    .map_err(|_| StorageError::Io("block count overflow".to_owned()))?,
            );
            for idx in 0..num_blocks {
                let cv = self
                    .completed_cvs
                    .get(&idx)
                    .copied()
                    .ok_or(StorageError::CorruptedBlock { block_index: idx })?;
                ordered_cvs.push(cv);
            }
            fold_chaining_values(total_bytes, &ordered_cvs)?
        };

        file.sync_data()
            .map_err(|e| StorageError::Io(e.to_string()))?;
        dm_platform::finalize_partial_attributes(file, self.fs_kind);

        // Explicitly drop the OS file handle BEFORE finalize applies MOTW & atomic rename.
        self.file.take();

        Ok(CompletedWriterSummary {
            partial_path: self.partial_path.clone(),
            total_bytes,
            blake3_hex: blake3_hash.to_hex().to_string(),
            fs_kind: self.fs_kind,
            supports_motw: self.supports_motw,
            peak_inflight_bytes: 0,
        })
    }
}

fn closed_during_move() -> StorageError {
    StorageError::Io("the move was stopped".to_owned())
}

fn insert_merged_interval(intervals: &mut Vec<(u32, u32)>, new_iv: (u32, u32)) {
    if new_iv.0 >= new_iv.1 {
        return;
    }
    intervals.push(new_iv);
    intervals.sort_unstable_by_key(|&(s, _)| s);

    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(intervals.len());
    for (s, e) in intervals.drain(..) {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
            continue;
        }
        merged.push((s, e));
    }
    *intervals = merged;
}
