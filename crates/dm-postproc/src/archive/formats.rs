//! Per-format audited custom entry extractors (`zip`, `7z`, `tar.*`).
//!
//! **Golden rule:** NEVER call `ZipArchive::extract()` or `tar::Archive::unpack()`.
//! Every entry passes `sanitize_member_path`, `SeenPaths`, link/special-node refusal,
//! canonical staging containment, `copy_budgeted`, safe Unix mode masking, and
//! unconditional OS MOTW propagation before leaving staging.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dm_platform::{RawMotw, apply_raw_motw};
use tar::EntryType;

use crate::archive::budget::{ExtractBudget, copy_budgeted};
#[cfg(unix)]
use crate::archive::sanitize::sanitize_unix_file_mode;
use crate::archive::sanitize::{
    SeenPaths, is_allowed_unix_dir_type, is_allowed_unix_file_type, sanitize_member_path,
    verify_parent_inside_staging,
};
use crate::archive::{ArchiveError, ArchiveFormat};

/// Windows `FILE_ATTRIBUTE_REPARSE_POINT` (symlinks / junctions / mount points).
const WIN_ATTR_REPARSE_POINT: u32 = 0x0400;
/// 7-Zip convention flag indicating POSIX mode bits are packed in upper 16 bits.
const SEVENZ_UNIX_EXT_FLAG: u32 = 0x8000;

/// Summary counters accumulated during extraction.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FormatStats {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub motw_applied: u64,
}

fn create_safe_dir(
    canonical_staging: &Path,
    staging_root: &Path,
    rel: &Path,
) -> Result<PathBuf, ArchiveError> {
    let dest = staging_root.join(rel);
    fs::create_dir_all(&dest)?;
    verify_parent_inside_staging(canonical_staging, &dest)?;
    Ok(dest)
}

struct WriteTarget<'a> {
    canonical_staging: &'a Path,
    staging_root: &'a Path,
    budget: &'a mut ExtractBudget,
    motw: Option<&'a RawMotw>,
    stats: &'a mut FormatStats,
}

/// What cannot be decoded in an encrypted archive was most likely decoded with a wrong password.
/// Errors of the disk and a stop by the user stay what they are.
fn or_password(error: ArchiveError, encrypted: bool) -> ArchiveError {
    let decoding = match &error {
        ArchiveError::Io(e) => e.raw_os_error().is_none() && e.kind() != io::ErrorKind::Interrupted,
        ArchiveError::Corrupt(_) => true,
        _ => false,
    };
    if encrypted && decoding {
        ArchiveError::InvalidPassword
    } else {
        error
    }
}

fn extract_regular_file<R: Read + ?Sized>(
    target: &mut WriteTarget<'_>,
    rel: &Path,
    reader: &mut R,
    raw_unix_mode: Option<u32>,
) -> Result<(), ArchiveError> {
    let dest = target.staging_root.join(rel);
    let parent = dest.parent().ok_or(ArchiveError::InvalidPath(
        crate::archive::sanitize::MemberPathError::Empty,
    ))?;
    fs::create_dir_all(parent)?;
    verify_parent_inside_staging(target.canonical_staging, parent)?;

    // Create strictly new regular file (never follow an existing symlink).
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&dest)?;

    let written = match copy_budgeted(reader, &mut out, target.budget) {
        Ok(n) => n,
        Err(crate::archive::budget::CopyBudgetError::Bomb(b)) => {
            return Err(ArchiveError::BombLimit(b));
        }
        Err(crate::archive::budget::CopyBudgetError::Io(e)) => {
            return Err(ArchiveError::Io(e));
        }
    };
    out.flush_compat()?;
    drop(out);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = raw_unix_mode.map_or(0o0644, sanitize_unix_file_mode);
        fs::set_permissions(&dest, fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = raw_unix_mode;
    }

    // Unconditional OS MOTW propagation BEFORE the file ever leaves staging.
    if let Some(m) = target.motw {
        apply_raw_motw(&dest, m)?;
        target.stats.motw_applied = target.stats.motw_applied.saturating_add(1);
    }

    target.stats.files = target.stats.files.saturating_add(1);
    target.stats.bytes = target.stats.bytes.saturating_add(written);
    Ok(())
}

trait FlushCompat {
    fn flush_compat(&mut self) -> io::Result<()>;
}

impl FlushCompat for File {
    fn flush_compat(&mut self) -> io::Result<()> {
        io::Write::flush(self)
    }
}

pub(crate) fn extract_zip(
    archive_path: &Path,
    staging_root: &Path,
    canonical_staging: &Path,
    password: Option<&str>,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
) -> Result<FormatStats, ArchiveError> {
    let file = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| ArchiveError::Corrupt(format!("invalid zip archive: {e}")))?;

    let mut stats = FormatStats::default();
    for idx in 0..archive.len() {
        budget.record_entry()?;
        let mut entry =
            match password {
                Some(pw) => archive.by_index_decrypt(idx, pw.as_bytes()),
                None => archive.by_index(idx),
            }
            .map_err(|e| match e {
                zip::result::ZipError::InvalidPassword
                | zip::result::ZipError::UnsupportedArchive(
                    zip::result::ZipError::PASSWORD_REQUIRED,
                ) => ArchiveError::InvalidPassword,
                other => ArchiveError::Corrupt(format!("zip entry {idx} error: {other}")),
            })?;

        let raw_name = entry
            .name()
            .map_err(|e| ArchiveError::Corrupt(format!("zip entry {idx} invalid name: {e}")))?
            .into_owned();
        // Refuse symlinks and non-regular/non-dir Unix types fail-closed.
        if entry.is_symlink() {
            return Err(ArchiveError::ForbiddenEntryType(raw_name, "symlink"));
        }
        let is_dir = entry.is_dir() || raw_name.ends_with('/') || raw_name.ends_with('\\');
        let unix_mode = entry.unix_mode();
        if let Some(m) = unix_mode {
            let allowed = if is_dir {
                is_allowed_unix_dir_type(m)
            } else {
                is_allowed_unix_file_type(m)
            };
            if !allowed {
                return Err(ArchiveError::ForbiddenEntryType(
                    raw_name,
                    "special node or link",
                ));
            }
        }

        let rel = sanitize_member_path(&raw_name)?;
        seen.record(&rel)?;

        if is_dir {
            let _ = create_safe_dir(canonical_staging, staging_root, &rel)?;
            stats.dirs = stats.dirs.saturating_add(1);
        } else {
            let mut target = WriteTarget {
                canonical_staging,
                staging_root,
                budget,
                motw,
                stats: &mut stats,
            };
            let encrypted = entry.encrypted();
            extract_regular_file(&mut target, &rel, &mut entry, unix_mode)
                .map_err(|e| or_password(e, encrypted))?;
        }
    }
    Ok(stats)
}

/// An archive names the memory that it wants. 7-Zip takes 256 MiB at its highest level.
const MAX_DICTIONARY_KB: u32 = 1024 * 1024;

pub(crate) fn extract_sevenz(
    archive_path: &Path,
    staging_root: &Path,
    canonical_staging: &Path,
    password: Option<&str>,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
) -> Result<FormatStats, ArchiveError> {
    let pw = match password {
        Some(p) => sevenz_rust2::Password::from(p),
        None => sevenz_rust2::Password::empty(),
    };
    let reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
        File::open(archive_path)?,
        pw,
        MAX_DICTIONARY_KB as usize,
    )
    .map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("password") {
            ArchiveError::InvalidPassword
        } else {
            ArchiveError::Corrupt(format!("invalid 7z archive: {msg}"))
        }
    })?;
    drive_sevenz_reader(reader, staging_root, canonical_staging, budget, seen, motw)
}

pub(crate) fn extract_sevenz_reader<R: Read + io::Seek>(
    source: R,
    staging_root: &Path,
    canonical_staging: &Path,
    password: Option<&str>,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
) -> Result<FormatStats, ArchiveError> {
    let pw = match password {
        Some(p) => sevenz_rust2::Password::from(p),
        None => sevenz_rust2::Password::empty(),
    };
    let reader =
        sevenz_rust2::ArchiveReader::new_with_memory_limit(source, pw, MAX_DICTIONARY_KB as usize)
            .map_err(|e| {
                let msg = e.to_string();
                if msg.to_ascii_lowercase().contains("password") {
                    ArchiveError::InvalidPassword
                } else {
                    ArchiveError::Corrupt(format!("invalid multi-volume 7z archive: {msg}"))
                }
            })?;
    drive_sevenz_reader(reader, staging_root, canonical_staging, budget, seen, motw)
}

fn drive_sevenz_reader<R: Read + io::Seek>(
    mut reader: sevenz_rust2::ArchiveReader<R>,
    staging_root: &Path,
    canonical_staging: &Path,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
) -> Result<FormatStats, ArchiveError> {
    let mut stats = FormatStats::default();
    let mut inner_err: Option<ArchiveError> = None;
    let mut coders = reader.archive().blocks.iter().flat_map(|b| &b.coders);
    let encrypted =
        coders.any(|c| c.encoder_method_id() == sevenz_rust2::EncoderMethod::ID_AES256_SHA256);

    let walk_res = reader.for_each_entries(|entry, data_reader| {
        if let Err(e) = (|| -> Result<(), ArchiveError> {
            budget.record_entry()?;

            if entry.is_anti_item() {
                return Err(ArchiveError::ForbiddenEntryType(
                    entry.name().to_owned(),
                    "anti-item",
                ));
            }
            let attrs = entry.windows_attributes();
            if entry.has_windows_attributes && (attrs & WIN_ATTR_REPARSE_POINT) != 0 {
                return Err(ArchiveError::ForbiddenEntryType(
                    entry.name().to_owned(),
                    "reparse point / symlink",
                ));
            }
            let unix_mode = if entry.has_windows_attributes && (attrs & SEVENZ_UNIX_EXT_FLAG) != 0 {
                Some((attrs >> 16) & 0xFFFF)
            } else {
                None
            };
            if let Some(m) = unix_mode {
                let allowed = if entry.is_directory() {
                    is_allowed_unix_dir_type(m)
                } else {
                    is_allowed_unix_file_type(m)
                };
                if !allowed {
                    return Err(ArchiveError::ForbiddenEntryType(
                        entry.name().to_owned(),
                        "special node or link",
                    ));
                }
            }

            let rel = sanitize_member_path(entry.name())?;
            seen.record(&rel)?;

            if entry.is_directory() {
                let _ = create_safe_dir(canonical_staging, staging_root, &rel)?;
                stats.dirs = stats.dirs.saturating_add(1);
            } else {
                let mut target = WriteTarget {
                    canonical_staging,
                    staging_root,
                    budget,
                    motw,
                    stats: &mut stats,
                };
                extract_regular_file(&mut target, &rel, data_reader, unix_mode)?;
            }
            Ok(())
        })() {
            inner_err = Some(e);
            return Ok(false);
        }
        Ok(true)
    });

    if let Some(err) = inner_err {
        return Err(or_password(err, encrypted));
    }
    walk_res.map_err(|e| {
        let msg = e.to_string();
        if msg.to_ascii_lowercase().contains("password") {
            ArchiveError::InvalidPassword
        } else {
            or_password(
                ArchiveError::Corrupt(format!("7z extraction error: {msg}")),
                encrypted,
            )
        }
    })?;
    Ok(stats)
}

pub(crate) fn extract_tar_family(
    archive_path: &Path,
    format: ArchiveFormat,
    staging_root: &Path,
    canonical_staging: &Path,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
) -> Result<FormatStats, ArchiveError> {
    let file = BufReader::new(File::open(archive_path)?);
    let decoder: Box<dyn Read> = match format {
        ArchiveFormat::Tar => Box::new(file),
        ArchiveFormat::TarGz => Box::new(flate2::read::GzDecoder::new(file)),
        ArchiveFormat::TarBz2 => Box::new(bzip2::read::BzDecoder::new(file)),
        ArchiveFormat::TarZst => {
            let dec = ruzstd::decoding::StreamingDecoder::new(file)
                .map_err(|e| ArchiveError::Corrupt(format!("invalid zstd stream: {e}")))?;
            Box::new(dec)
        }
        ArchiveFormat::TarXz => Box::new(lzma_rust2::XzReader::new_mem_limit(
            file,
            true,
            MAX_DICTIONARY_KB,
        )),
        ArchiveFormat::Zip | ArchiveFormat::SevenZ | ArchiveFormat::Rar => {
            return Err(ArchiveError::UnsupportedFormat(format!(
                "internal dispatch mismatch for {format:?}"
            )));
        }
    };

    let between_files = Rc::new(Cell::new(MAX_TAR_HEADER_BYTES));
    let mut archive = tar::Archive::new(HeaderLimit {
        inner: decoder,
        left: Rc::clone(&between_files),
    });
    let mut stats = FormatStats::default();
    let entries = archive
        .entries()
        .map_err(|e| ArchiveError::Corrupt(format!("invalid tar stream: {e}")))?;

    for item in entries {
        let mut entry =
            item.map_err(|e| ArchiveError::Corrupt(format!("corrupt tar entry: {e}")))?;
        budget.record_entry()?;

        let entry_type = entry.header().entry_type();
        // Remarks about the whole archive, which `git archive` and GitHub write.
        if entry_type == EntryType::XGlobalHeader {
            between_files.set(MAX_TAR_HEADER_BYTES);
            continue;
        }
        let raw_name = entry
            .path()
            .map_err(|e| ArchiveError::Corrupt(format!("invalid tar path: {e}")))?
            .to_string_lossy()
            .into_owned();

        // Fail closed on symlinks, hardlinks, FIFOs, sockets, and device nodes.
        match entry_type {
            EntryType::Regular | EntryType::Continuous | EntryType::Directory => {}
            EntryType::Symlink => {
                return Err(ArchiveError::ForbiddenEntryType(raw_name, "symlink"));
            }
            EntryType::Link => {
                return Err(ArchiveError::ForbiddenEntryType(raw_name, "hardlink"));
            }
            EntryType::Fifo => {
                return Err(ArchiveError::ForbiddenEntryType(raw_name, "fifo"));
            }
            EntryType::Char | EntryType::Block => {
                return Err(ArchiveError::ForbiddenEntryType(raw_name, "device node"));
            }
            _ => {
                return Err(ArchiveError::ForbiddenEntryType(
                    raw_name,
                    "unsupported special entry",
                ));
            }
        }

        let rel = sanitize_member_path(&raw_name)?;
        seen.record(&rel)?;
        let raw_mode = entry.header().mode().ok();

        if entry_type == EntryType::Directory {
            let _ = create_safe_dir(canonical_staging, staging_root, &rel)?;
            stats.dirs = stats.dirs.saturating_add(1);
        } else {
            let mut target = WriteTarget {
                canonical_staging,
                staging_root,
                budget,
                motw,
                stats: &mut stats,
            };
            // The budget counts these bytes.
            between_files.set(u64::MAX);
            extract_regular_file(&mut target, &rel, &mut entry, raw_mode)?;
        }
        between_files.set(MAX_TAR_HEADER_BYTES);
    }
    Ok(stats)
}

/// The most that a tar archive may hold between the contents of two files. Long names are there, and
/// the `tar` crate reads them into memory as a whole, however long they claim to be.
const MAX_TAR_HEADER_BYTES: u64 = 1024 * 1024;

/// Ends an archive when more than `left` bytes are read before `left` is set again.
struct HeaderLimit<R> {
    inner: R,
    left: Rc<Cell<u64>>,
}

impl<R: Read> Read for HeaderLimit<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        let left = self.left.get().checked_sub(read as u64);
        self.left
            .set(left.ok_or_else(|| io::Error::other("the names in it are too long"))?);
        Ok(read)
    }
}
