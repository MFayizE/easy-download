//! Audited, 100% pure-Rust safe archive extraction engine (`ADR-018`, `T15`–`T17`).
//!
//! Defenses enforced unconditionally across every supported format (`.zip`, `.7z`,
//! `.tar`, `.tar.gz`, `.tar.bz2`, `.tar.zst`, `.tar.xz`):
//! - Free-space check of the declared size, before anything is created
//! - Same-volume sibling staging directory (`.downdeck-extract-<uuid>/`) with RAII cleanup
//! - Fail-closed member path validation (zip-slip, drive/UNC, BiDi, NUL, reserved names)
//! - **`CVE-2026-58052`** NTFS ADS rejection (`:` anywhere in member name)
//! - Fail-closed rejection of symlinks, hardlinks, FIFOs, sockets, device nodes, anti-items
//! - Unix SUID/SGID/sticky stripping (`mode & 0o0777`)
//! - Streaming actual-byte decompression-bomb bounds (`ExtractBudget`)
//! - Unconditional parent-to-child OS MOTW propagation before leaving staging
//! - Smart single-folder unwrap & TOCTOU-safe non-clobbering move
//! - Verified-only source archive cleanup (`delete_archive_after_extract = false` default)

pub mod beside;
pub mod budget;
pub mod formats;
pub mod multivolume;
pub mod rar;
pub mod sanitize;
pub mod space;

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use dm_platform::{OriginMetadata, PlatformError, read_origin_or_raw_motw, rename_noreplace};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::media::private_temp::remove_folder;

pub use beside::{archive_stem, extract_beside, split_part};
pub use budget::{BombLimitError, ExtractBudget, ExtractLimits};
pub use multivolume::{MultiVolumeSet, inspect_multivolume};
pub use sanitize::{MemberPathError, SeenPaths, sanitize_member_path};

/// Supported archive formats (`.rar` requires an explicit external sidecar via
/// [`rar::extract_rar_with_sidecar`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarBz2,
    TarZst,
    TarXz,
    Rar,
}

impl ArchiveFormat {
    /// Detects a supported archive format from its filename extension.
    pub fn detect(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let ext = path.extension().and_then(|e| e.to_str());
        if name.ends_with(".tar.gz") || ext.is_some_and(|e| e.eq_ignore_ascii_case("tgz")) {
            Some(Self::TarGz)
        } else if name.ends_with(".tar.bz2") || ext.is_some_and(|e| e.eq_ignore_ascii_case("tbz2"))
        {
            Some(Self::TarBz2)
        } else if name.ends_with(".tar.zst") || ext.is_some_and(|e| e.eq_ignore_ascii_case("tzst"))
        {
            Some(Self::TarZst)
        } else if name.ends_with(".tar.xz") || ext.is_some_and(|e| e.eq_ignore_ascii_case("txz")) {
            Some(Self::TarXz)
        } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("tar")) {
            Some(Self::Tar)
        } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            Some(Self::Zip)
        } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("7z"))
            || (split_part(&name).is_some() && name.contains(".7z."))
        {
            Some(Self::SevenZ)
        } else if ext.is_some_and(|e| e.eq_ignore_ascii_case("rar")) {
            Some(Self::Rar)
        } else {
            None
        }
    }
}

/// Errors produced by safe archive extraction.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("unsupported archive format: {0}")]
    UnsupportedFormat(String),
    #[error("multi-volume archive is incomplete; missing part `{missing_part}`")]
    IncompleteMultiVolume { missing_part: String },
    #[error(
        "not enough free space to extract: {needed} bytes are needed and {available} are available"
    )]
    InsufficientDiskSpace { needed: u64, available: u64 },
    #[error("invalid or missing archive password")]
    InvalidPassword,
    #[error(
        "RAR archives need UnRAR or 7-Zip on this computer: approve it in the settings, under \
         Browser and video"
    )]
    NoRarProgram,
    #[error("corrupt or unreadable archive: {0}")]
    Corrupt(String),
    #[error("forbidden archive entry `{0}` ({1})")]
    ForbiddenEntryType(String, &'static str),
    #[error(transparent)]
    InvalidPath(#[from] MemberPathError),
    #[error(transparent)]
    BombLimit(#[from] BombLimitError),
    #[error("platform error: {0}")]
    Platform(#[from] PlatformError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Parameters controlling [`extract_archive`].
#[derive(Debug, Clone)]
pub struct ExtractRequest {
    pub archive_path: PathBuf,
    pub dest_dir: PathBuf,
    pub format_override: Option<ArchiveFormat>,
    pub password: Option<String>,
    pub limits: Option<ExtractLimits>,
    pub origin_fallback: Option<OriginMetadata>,
    pub delete_archive_after_extract: bool,
    pub require_checksum_verified: bool,
    pub checksum_verified: bool,
    /// Stops the extraction; the staging folder is removed.
    pub cancel: Option<CancellationToken>,
    /// Pretends that the destination has this much free space. Only tests set it.
    pub available_bytes_override_for_test: Option<u64>,
}

impl ExtractRequest {
    pub fn new(archive_path: impl Into<PathBuf>, dest_dir: impl Into<PathBuf>) -> Self {
        Self {
            archive_path: archive_path.into(),
            dest_dir: dest_dir.into(),
            format_override: None,
            password: None,
            limits: None,
            origin_fallback: None,
            delete_archive_after_extract: false,
            require_checksum_verified: false,
            checksum_verified: false,
            cancel: None,
            available_bytes_override_for_test: None,
        }
    }
}

/// Result report returned upon successful extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractReport {
    pub format: ArchiveFormat,
    pub files_extracted: u64,
    pub dirs_created: u64,
    pub bytes_written: u64,
    pub motw_applied: u64,
    pub unwrapped_root: Option<String>,
    pub archive_deleted: bool,
    pub extracted_paths: Vec<PathBuf>,
}

/// RAII staging-directory guard guaranteeing full cleanup on ANY error/panic/abort.
pub(crate) struct StagingGuard {
    path: PathBuf,
    active: bool,
}

impl StagingGuard {
    pub(crate) fn create_sibling(dest_dir: &Path) -> Result<Self, ArchiveError> {
        fs::create_dir_all(dest_dir)?;
        let staging = dest_dir.join(format!(".downdeck-extract-{}", Uuid::now_v7()));
        fs::create_dir(&staging)?;
        Ok(Self {
            path: staging,
            active: true,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        if self.active {
            remove_folder(&self.path);
        }
    }
}

/// Appends a collision suffix (`name (1).ext`) when a destination path already exists.
fn next_non_clobber_path(target: &Path, attempt: u32) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if attempt == 0 {
        return target.to_path_buf();
    }
    let (stem, ext) = match file_name.rfind('.') {
        Some(idx) if idx > 0 => (&file_name[..idx], &file_name[idx..]),
        _ => (file_name.as_ref(), ""),
    };
    let mut name = OsString::from(stem);
    name.push(format!(" ({attempt}){ext}"));
    parent.join(name)
}

fn move_file_no_clobber(src: &Path, dst: &Path) -> Result<PathBuf, ArchiveError> {
    for attempt in 0..10_000u32 {
        let candidate = next_non_clobber_path(dst, attempt);
        match rename_noreplace(src, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(PlatformError::AlreadyExists) => {}
            Err(e) => return Err(ArchiveError::Platform(e)),
        }
    }
    Err(ArchiveError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exhausted collision suffixes moving extracted file",
    )))
}

fn resolve_safe_dest_dir(
    canonical_dest_root: &Path,
    dst_root: &Path,
    dir_name: &std::ffi::OsStr,
) -> Result<PathBuf, ArchiveError> {
    let base = dst_root.join(dir_name);
    for attempt in 0..10_000u32 {
        let candidate = next_non_clobber_path(&base, attempt);
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&candidate)?;
                let canon = candidate.canonicalize()?;
                if !canon.starts_with(canonical_dest_root) {
                    let _ = fs::remove_dir(&candidate);
                    return Err(ArchiveError::InvalidPath(MemberPathError::EscapesStaging));
                }
                return Ok(candidate);
            }
            Ok(meta) => {
                let ft = meta.file_type();
                if ft.is_symlink() || !ft.is_dir() {
                    // Never follow pre-existing symlinks or collide with regular files.
                    continue;
                }
                let canon = candidate.canonicalize()?;
                if !canon.starts_with(canonical_dest_root) {
                    // Existing directory resolves outside dest_dir; pick a fresh sibling name.
                    continue;
                }
                return Ok(candidate);
            }
            Err(err) => return Err(ArchiveError::Io(err)),
        }
    }
    Err(ArchiveError::Io(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "exhausted collision suffixes creating extracted directory",
    )))
}

pub(crate) fn move_tree_no_clobber(
    canonical_dest_root: &Path,
    src_root: &Path,
    dst_root: &Path,
    out_paths: &mut Vec<PathBuf>,
) -> Result<(), ArchiveError> {
    for entry in fs::read_dir(src_root)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let src_path = entry.path();
        let name = entry.file_name();
        if file_type.is_symlink() {
            return Err(ArchiveError::ForbiddenEntryType(
                src_path.to_string_lossy().into_owned(),
                "symlink in staging",
            ));
        }
        if file_type.is_dir() {
            let safe_dir = resolve_safe_dest_dir(canonical_dest_root, dst_root, &name)?;
            move_tree_no_clobber(canonical_dest_root, &src_path, &safe_dir, out_paths)?;
        } else {
            let dst_path = dst_root.join(&name);
            let final_path = move_file_no_clobber(&src_path, &dst_path)?;
            out_paths.push(final_path);
        }
    }
    Ok(())
}

/// Detects whether `staging_root` contains exactly one top-level directory and zero loose files.
pub(crate) fn detect_single_top_dir(
    staging_root: &Path,
) -> Result<Option<(PathBuf, String)>, ArchiveError> {
    let mut entries = fs::read_dir(staging_root)?;
    let Some(first) = entries.next() else {
        return Ok(None);
    };
    let first = first?;
    if entries.next().is_some() {
        return Ok(None);
    }
    let ftype = first.file_type()?;
    if ftype.is_dir() && !ftype.is_symlink() {
        let name = first.file_name().to_string_lossy().into_owned();
        Ok(Some((first.path(), name)))
    } else {
        Ok(None)
    }
}

/// Extracts an archive safely into `req.dest_dir` through a sibling staging directory.
pub fn extract_archive(req: &ExtractRequest) -> Result<ExtractReport, ArchiveError> {
    let (format, archive_size, chained_7z) = resolve_archive_source(req)?;
    let limits = req
        .limits
        .unwrap_or_else(|| ExtractLimits::for_archive_size(archive_size));

    space::check_free_space(req, format)?;

    let motw = read_origin_or_raw_motw(&req.archive_path, req.origin_fallback.as_ref())?;
    let staging = StagingGuard::create_sibling(&req.dest_dir)?;
    let canonical_staging = staging.path().canonicalize()?;

    let mut budget = ExtractBudget::new(archive_size, limits).with_cancel(req.cancel.clone());
    let mut seen = SeenPaths::default();

    // 5. Run audited custom per-entry extractor loop (never bulk .extract() / .unpack()).
    let stats = match format {
        ArchiveFormat::Zip => formats::extract_zip(
            &req.archive_path,
            staging.path(),
            &canonical_staging,
            req.password.as_deref(),
            &mut budget,
            &mut seen,
            motw.as_ref(),
        )?,
        ArchiveFormat::SevenZ => {
            if let Some(chained) = chained_7z {
                formats::extract_sevenz_reader(
                    chained,
                    staging.path(),
                    &canonical_staging,
                    req.password.as_deref(),
                    &mut budget,
                    &mut seen,
                    motw.as_ref(),
                )?
            } else {
                formats::extract_sevenz(
                    &req.archive_path,
                    staging.path(),
                    &canonical_staging,
                    req.password.as_deref(),
                    &mut budget,
                    &mut seen,
                    motw.as_ref(),
                )?
            }
        }
        ArchiveFormat::Tar
        | ArchiveFormat::TarGz
        | ArchiveFormat::TarBz2
        | ArchiveFormat::TarZst
        | ArchiveFormat::TarXz => formats::extract_tar_family(
            &req.archive_path,
            format,
            staging.path(),
            &canonical_staging,
            &mut budget,
            &mut seen,
            motw.as_ref(),
        )?,
        ArchiveFormat::Rar => {
            return Err(ArchiveError::UnsupportedFormat(
                ".rar requires an approved external sidecar (use extract_rar_with_sidecar)"
                    .to_owned(),
            ));
        }
    };

    // 6. Smart single-folder unwrap (avoid `foo/foo/...`).
    let (move_src, unwrapped_root) = match detect_single_top_dir(staging.path())? {
        Some((inner_path, name)) => (inner_path, Some(name)),
        None => (staging.path().to_path_buf(), None),
    };

    // 7. Expose atomically via non-clobbering renames with canonical dest containment.
    let canonical_dest_root = req.dest_dir.canonicalize()?;
    let mut extracted_paths = Vec::new();
    move_tree_no_clobber(
        &canonical_dest_root,
        &move_src,
        &req.dest_dir,
        &mut extracted_paths,
    )?;

    // Staging guard removes the empty staging directory when dropped cleanly.
    let mut archive_deleted = false;
    if req.delete_archive_after_extract && (!req.require_checksum_verified || req.checksum_verified)
    {
        fs::remove_file(&req.archive_path)?;
        archive_deleted = true;
    }

    Ok(ExtractReport {
        format,
        files_extracted: stats.files,
        dirs_created: stats.dirs,
        bytes_written: stats.bytes,
        motw_applied: stats.motw_applied,
        unwrapped_root,
        archive_deleted,
        extracted_paths,
    })
}

fn resolve_archive_source(
    req: &ExtractRequest,
) -> Result<(ArchiveFormat, u64, Option<multivolume::ChainedVolumeReader>), ArchiveError> {
    let mv_set = inspect_multivolume(&req.archive_path);
    if let Some(ref mv) = mv_set
        && let Some(ref missing_part) = mv.missing_part
    {
        return Err(ArchiveError::IncompleteMultiVolume {
            missing_part: missing_part.clone(),
        });
    }

    let is_multivolume_7z = mv_set.as_ref().is_some_and(|mv| {
        mv.parts.first().is_some_and(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|s| s.to_ascii_lowercase().contains(".7z."))
        })
    });
    let format = req
        .format_override
        .or_else(|| {
            if is_multivolume_7z {
                Some(ArchiveFormat::SevenZ)
            } else {
                ArchiveFormat::detect(&req.archive_path)
            }
        })
        .ok_or_else(|| {
            ArchiveError::UnsupportedFormat(req.archive_path.to_string_lossy().into_owned())
        })?;

    if is_multivolume_7z && let Some(ref mv) = mv_set {
        let reader = multivolume::ChainedVolumeReader::open(&mv.parts)?;
        let total = reader.total_len();
        Ok((format, total, Some(reader)))
    } else {
        Ok((format, fs::metadata(&req.archive_path)?.len(), None))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::time::Duration;

    use super::*;

    /// As when a program was just stopped: Windows holds its file for a moment longer.
    #[test]
    fn the_staging_folder_goes_when_its_file_is_let_go_later() {
        let dest = tempfile::tempdir().expect("tempdir");
        let staging = StagingGuard::create_sibling(dest.path()).expect("staging");
        let held = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(staging.path().join("big.bin"))
            .expect("file");
        let holder = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        drop(staging);
        holder.join().expect("holder");
        assert_eq!(fs::read_dir(dest.path()).expect("list").count(), 0);
    }
}
