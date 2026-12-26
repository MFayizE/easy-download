//! Safe multi-file torrent layout, partial `selected_files` boundary pad
//! isolation (`.downdeck-bt-pad-<info_hash>.ddpart`), unconditional OS MOTW tagging,
//! and TOCTOU-safe non-clobbering atomic rename (`T24`).

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::path::{Component, Path, PathBuf};

use dm_platform::{OriginMetadata, PlatformError, VolumeInfo, apply_motw, probe_volume};
use dm_protocol::PARTIAL_FILE_EXTENSION;
use tokio_util::sync::CancellationToken;

use crate::torrent::metadata::{TorrentError, TorrentMetadata, sha1_bytes};

/// Mapping of one torrent file into staging and final paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutFile {
    pub index: usize,
    pub selected: bool,
    pub relative_path: String,
    pub start_offset: u64,
    pub length: u64,
    pub partial_path: PathBuf,
    pub final_path: PathBuf,
}

/// Exact slice of a piece mapped to a single file (or hidden staging pad).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSlice {
    pub file_index: usize,
    pub is_pad: bool,
    /// Offset inside `piece_bytes`.
    pub piece_offset: usize,
    /// Target offset inside the destination file (or pad file).
    pub file_offset: u64,
    pub len: usize,
}

/// Describes one piece's byte span in the concatenated torrent stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PieceSpan {
    pub index: u32,
    pub start: u64,
    pub length: u64,
    pub expected_sha1: [u8; 20],
    pub needed: bool,
}

/// RAII guard for the hidden partial-selection boundary pad file.
/// Always deletes `.downdeck-bt-pad-<info_hash>.ddpart` on completion or error drop.
pub struct StagingPadGuard {
    path: Option<PathBuf>,
}

impl StagingPadGuard {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn remove_now(&mut self) {
        if let Some(p) = self.path.take() {
            let _ = fs::remove_file(p);
        }
    }
}

impl Drop for StagingPadGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.path {
            let _ = fs::remove_file(p);
        }
    }
}

/// Complete, validated disk layout for a torrent transfer inside `dest_dir`.
pub struct TorrentLayout {
    pub dest_dir: PathBuf,
    pub files: Vec<LayoutFile>,
    pub pieces: Vec<PieceSpan>,
    pub pad_path: PathBuf,
    pub has_unselected_files: bool,
    pub volume: VolumeInfo,
}

/// Builds and validates a [`TorrentLayout`] inside `dest_dir`.
///
/// When `selected_files` is `Some(indices)`, unselected files are NEVER created
/// in `dest_dir`; any bytes belonging to unselected neighbor files that share a
/// boundary piece with a selected file are routed strictly into the hidden
/// `.downdeck-bt-pad-<info_hash>.ddpart` pad file.
#[allow(clippy::too_many_lines)]
pub fn build_layout(
    meta: &TorrentMetadata,
    dest_dir: &Path,
    selected_files: Option<&[usize]>,
) -> Result<TorrentLayout, TorrentError> {
    if dest_dir.as_os_str().is_empty() {
        return Err(TorrentError::UnsafePath {
            path: String::new(),
            reason: "destination directory cannot be empty".to_owned(),
        });
    }
    fs::create_dir_all(dest_dir).map_err(|e| TorrentError::UnsafePath {
        path: dest_dir.display().to_string(),
        reason: e.to_string(),
    })?;
    let volume = probe_volume(dest_dir).map_err(|e| TorrentError::UnsafePath {
        path: dest_dir.display().to_string(),
        reason: e.to_string(),
    })?;

    let selected_set: Option<HashSet<usize>> = if let Some(sel) = selected_files {
        if sel.is_empty() {
            return Err(TorrentError::InvalidSelection(0));
        }
        let mut set = HashSet::with_capacity(sel.len());
        for &idx in sel {
            if idx >= meta.files.len() {
                return Err(TorrentError::InvalidSelection(idx));
            }
            set.insert(idx);
        }
        Some(set)
    } else {
        None
    };

    let mut files = Vec::with_capacity(meta.files.len());
    let mut selected_total = 0u64;
    let mut has_unselected = false;

    for entry in &meta.files {
        let selected = selected_set
            .as_ref()
            .is_none_or(|set| set.contains(&entry.index));
        if selected {
            selected_total = selected_total.saturating_add(entry.length);
        } else {
            has_unselected = true;
        }
        let mut final_path = dest_dir.to_path_buf();
        for seg in &entry.segments {
            final_path.push(seg);
        }
        let mut part_os = final_path.as_os_str().to_os_string();
        part_os.push(".");
        part_os.push(PARTIAL_FILE_EXTENSION);
        let partial_path = PathBuf::from(part_os);

        files.push(LayoutFile {
            index: entry.index,
            selected,
            relative_path: entry.relative_path.clone(),
            start_offset: entry.offset,
            length: entry.length,
            partial_path,
            final_path,
        });
    }

    if let Some(max_fs) = volume.max_file_size {
        for f in files.iter().filter(|f| f.selected) {
            if f.length > max_fs {
                return Err(TorrentError::UnsafePath {
                    path: f.relative_path.clone(),
                    reason: format!(
                        "file size {} exceeds volume limit {} (e.g. FAT32)",
                        f.length, max_fs
                    ),
                });
            }
        }
    }
    let _ = selected_total;

    let pieces = piece_spans(meta, &files)?;
    let pad_path = dest_dir.join(format!(
        ".downdeck-bt-pad-{}.{PARTIAL_FILE_EXTENSION}",
        meta.info_hash_hex()
    ));

    Ok(TorrentLayout {
        dest_dir: dest_dir.to_path_buf(),
        files,
        pieces,
        pad_path,
        has_unselected_files: has_unselected,
        volume,
    })
}

/// Every piece of `meta`, with a mark for those that hold bytes of a selected file.
fn piece_spans(
    meta: &TorrentMetadata,
    files: &[LayoutFile],
) -> Result<Vec<PieceSpan>, TorrentError> {
    let mut pieces = Vec::with_capacity(meta.piece_hashes_v1.len());
    for (i, &sha1) in meta.piece_hashes_v1.iter().enumerate() {
        let idx = u32::try_from(i).map_err(|_| TorrentError::TooManyPieces)?;
        let start = u64::from(idx).saturating_mul(meta.piece_length);
        let end = start
            .saturating_add(meta.piece_length)
            .min(meta.total_length);
        pieces.push(PieceSpan {
            index: idx,
            start,
            length: end.saturating_sub(start),
            expected_sha1: sha1,
            needed: overlapping(files, start, end).any(|f| f.selected),
        });
    }
    Ok(pieces)
}

/// The files with bytes in `[start, end)`. `files` is in the order of the offsets.
fn overlapping(
    files: &[LayoutFile],
    start: u64,
    end: u64,
) -> impl Iterator<Item = &LayoutFile> + use<'_> {
    let first = files.partition_point(|f| f.start_offset.saturating_add(f.length) <= start);
    files[first..]
        .iter()
        .take_while(move |f| f.start_offset < end)
        .filter(|f| f.length > 0)
}

/// Cheap snapshot of everything needed to re-verify staged pieces off the async runtime.
#[derive(Debug, Clone)]
pub struct StagedProbe {
    pub files: Vec<LayoutFile>,
    pub pad_path: PathBuf,
    pub pieces: Vec<PieceSpan>,
}

impl StagedProbe {
    /// The finished files of a torrent, wherever they are now. `landed` names the path for each
    /// file index that is there.
    pub(super) fn of_landed(
        meta: &TorrentMetadata,
        landed: &[(usize, PathBuf)],
    ) -> Result<Self, TorrentError> {
        let mut files: Vec<LayoutFile> = meta
            .files
            .iter()
            .map(|entry| LayoutFile {
                index: entry.index,
                selected: false,
                relative_path: String::new(),
                start_offset: entry.offset,
                length: entry.length,
                partial_path: PathBuf::new(),
                final_path: PathBuf::new(),
            })
            .collect();
        for (index, path) in landed {
            let file = files
                .get_mut(*index)
                .ok_or(TorrentError::InvalidSelection(*index))?;
            file.selected = true;
            file.partial_path.clone_from(path);
        }
        let pieces = piece_spans(meta, &files)?;
        Ok(Self {
            files,
            pad_path: PathBuf::new(),
            pieces,
        })
    }

    /// Re-hashes every `needed` piece from the staged `.ddpart` files (and the boundary pad file
    /// when it survived); returns one flag per entry of `pieces`. A missing / short / corrupt
    /// span simply yields `false` so that piece is fetched again — never an error.
    #[must_use]
    pub fn verify(&self) -> Vec<bool> {
        self.verify_until(&CancellationToken::new())
    }

    /// [`Self::verify`], which stops early once `cancel` is set.
    pub(super) fn verify_until(&self, cancel: &CancellationToken) -> Vec<bool> {
        self.pieces
            .iter()
            .map(|p| p.needed && !cancel.is_cancelled() && self.read(p).is_some())
            .collect()
    }

    /// The bytes of a piece, if all of them are there and their hash is right.
    pub(super) fn read(&self, piece: &PieceSpan) -> Option<Vec<u8>> {
        let len = usize::try_from(piece.length).ok()?;
        let mut buf = vec![0u8; len];
        for slice in slices(&self.files, piece.start, len) {
            let path = if slice.is_pad {
                &self.pad_path
            } else {
                &self.files[slice.file_index].partial_path
            };
            let file = File::open(path).ok()?;
            let dst = &mut buf[slice.piece_offset..slice.piece_offset + slice.len];
            let read = dm_platform::read_at_offset(&file, slice.file_offset, dst).ok()?;
            if read < slice.len {
                return None;
            }
        }
        (sha1_bytes(&buf) == piece.expected_sha1).then_some(buf)
    }

    /// How many bytes of a piece belong to selected files.
    pub(super) fn selected_len(&self, piece: &PieceSpan) -> u64 {
        let end = piece.start + piece.length;
        overlapping(&self.files, piece.start, end)
            .filter(|f| f.selected)
            .map(|f| (f.start_offset + f.length).min(end) - f.start_offset.max(piece.start))
            .sum()
    }

    /// The size of all selected files.
    pub(super) fn selected_size(&self) -> u64 {
        let selected = self.files.iter().filter(|f| f.selected);
        selected.map(|f| f.length).sum()
    }

    /// Whether all bytes of a piece are in selected files, so that others may have it.
    pub(super) fn may_offer(&self, piece: &PieceSpan) -> bool {
        self.selected_len(piece) == piece.length
    }

    /// Whether every selected file is there with its size.
    pub(super) fn files_are_there(&self) -> bool {
        self.files.iter().filter(|f| f.selected).all(|f| {
            fs::metadata(&f.partial_path).is_ok_and(|m| m.is_file() && m.len() == f.length)
        })
    }
}

/// Exact per-file slices of the byte range `[piece_start, piece_start + piece_len)`.
fn slices(files: &[LayoutFile], piece_start: u64, piece_len: usize) -> Vec<FileSlice> {
    let piece_end = piece_start.saturating_add(piece_len as u64);
    let mut out = Vec::new();
    for f in overlapping(files, piece_start, piece_end) {
        let f_start = f.start_offset;
        let f_end = f.start_offset.saturating_add(f.length);
        let overlap_start = piece_start.max(f_start);
        let overlap_end = piece_end.min(f_end);
        let len_u64 = overlap_end.saturating_sub(overlap_start);
        let Ok(len) = usize::try_from(len_u64) else {
            continue;
        };
        let Ok(piece_offset) = usize::try_from(overlap_start.saturating_sub(piece_start)) else {
            continue;
        };
        out.push(FileSlice {
            file_index: f.index,
            is_pad: !f.selected,
            piece_offset,
            file_offset: if f.selected {
                overlap_start.saturating_sub(f_start)
            } else {
                overlap_start
            },
            len,
        });
    }
    out
}

impl TorrentLayout {
    /// Snapshot for [`StagedProbe::verify`] (run it inside `spawn_blocking`).
    #[must_use]
    pub fn staged_probe(&self) -> StagedProbe {
        StagedProbe {
            files: self.files.clone(),
            pad_path: self.pad_path.clone(),
            pieces: self.pieces.clone(),
        }
    }

    /// Computes exact per-file write slices for a verified piece, routing bytes
    /// belonging to unselected neighbor files strictly into the hidden staging pad.
    pub fn slices_for_piece(&self, piece_start: u64, piece_len: usize) -> Vec<FileSlice> {
        slices(&self.files, piece_start, piece_len)
    }

    /// Writes a verified piece's bytes strictly into selected `.ddpart` files
    /// (and hidden pad for unselected boundary overlap bytes).
    /// Creates parent directories safely without traversing pre-existing symlinks.
    pub fn write_verified_piece(
        &self,
        piece_start: u64,
        data: &[u8],
        pad_guard: &mut Option<StagingPadGuard>,
    ) -> std::io::Result<()> {
        let canonical_root = self.dest_dir.canonicalize()?;
        for slice in self.slices_for_piece(piece_start, data.len()) {
            let chunk = &data[slice.piece_offset..slice.piece_offset + slice.len];
            if slice.is_pad {
                if pad_guard.is_none() {
                    *pad_guard = Some(StagingPadGuard {
                        path: Some(self.pad_path.clone()),
                    });
                }
                let pad_file = OpenOptions::new()
                    .create(true)
                    .read(true)
                    .write(true)
                    .truncate(false)
                    .open(&self.pad_path)?;
                dm_platform::write_all_at_offset(&pad_file, slice.file_offset, chunk)?;
            } else {
                let lf = &self.files[slice.file_index];
                ensure_safe_parent_dirs(&self.dest_dir, &canonical_root, &lf.partial_path)?;
                let fh = open_partial_file(&lf.partial_path)?;
                // Pieces come in any order. Without this, NTFS fills the gap before each of them
                // with zeros.
                if fh.metadata()?.len() == 0 {
                    dm_platform::prepare_partial_file(&fh, lf.length, self.volume.fs_kind)
                        .map_err(|e| match e {
                            PlatformError::Io(e) => e,
                            e => std::io::Error::other(e),
                        })?;
                }
                dm_platform::write_all_at_offset(&fh, slice.file_offset, chunk)?;
            }
        }
        Ok(())
    }

    /// Returns a `StagingPadGuard` ensuring cleanup even if a caller exits early.
    pub fn pad_guard(&self) -> StagingPadGuard {
        StagingPadGuard {
            path: Some(self.pad_path.clone()),
        }
    }
}

/// Applies OS MOTW unconditionally to every completed selected file BEFORE
/// renaming non-clobberingly from `<file>.ddpart` -> `<file>`, and removes the
/// hidden boundary pad file.
pub fn finalize_selected_files(
    layout: &TorrentLayout,
    origin: &OriginMetadata,
    overwrite_existing: bool,
    pad_guard: &mut Option<StagingPadGuard>,
) -> Result<Vec<PathBuf>, PlatformError> {
    let canonical_root = layout.dest_dir.canonicalize()?;
    let mut landed = Vec::new();

    for f in layout.files.iter().filter(|f| f.selected) {
        ensure_safe_parent_dirs(&layout.dest_dir, &canonical_root, &f.final_path)?;
        if f.length == 0 && !f.partial_path.exists() {
            let _ = File::create(&f.partial_path)?;
        }
        let fh = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&f.partial_path)?;
        fh.sync_all()?;
        dm_platform::finalize_partial_attributes(&fh, layout.volume.fs_kind);
        drop(fh);

        if let Err(err) = apply_motw(&f.partial_path, origin)
            && layout.volume.supports_motw
        {
            return Err(err);
        }

        if overwrite_existing {
            dm_platform::rename_replace(&f.partial_path, &f.final_path)?;
        } else {
            dm_platform::rename_noreplace(&f.partial_path, &f.final_path)?;
        }
        let _ = dm_platform::sync_parent_dir(&f.final_path);
        landed.push(f.final_path.clone());
    }

    if let Some(g) = pad_guard.as_mut() {
        g.remove_now();
    } else {
        let _ = fs::remove_file(&layout.pad_path);
    }

    Ok(landed)
}

fn open_partial_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
}

fn ensure_safe_parent_dirs(
    dest_dir: &Path,
    canonical_root: &Path,
    target_path: &Path,
) -> std::io::Result<()> {
    let Some(parent) = target_path.parent() else {
        return Ok(());
    };
    if parent == dest_dir {
        return Ok(());
    }
    let rel_parent = parent.strip_prefix(dest_dir).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::PermissionDenied, "escapes dest_dir")
    })?;
    let mut cur = dest_dir.to_path_buf();
    for seg in rel_parent.components() {
        if let Component::Normal(s) = seg {
            cur.push(s);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            format!("refusing symlink or non-directory `{}`", cur.display()),
                        ));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&cur)?;
                }
                Err(e) => return Err(e),
            }
        }
    }
    let canonical_parent = parent.canonicalize()?;
    if !canonical_parent.starts_with(canonical_root) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "resolved parent escapes dest_dir",
        ));
    }
    Ok(())
}
