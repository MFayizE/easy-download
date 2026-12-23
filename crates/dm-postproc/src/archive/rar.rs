//! External `.rar` / `.part1.rar` sidecar extraction bridge (`ADR-006`, `CVE-2026-58052`).
//!
//! UnRAR is non-free and is NEVER linked or bundled in core installers.
//! This module accepts **only** a [`VerifiedSidecar`] (`SevenZip` or `Unrar`),
//! invokes it strictly via `argv` (`-p-` default so it never blocks on stdin),
//! and runs [`audit_staging_tree`] over the entire staging directory BEFORE
//! moving any file outside staging — defeating `CVE-2026-58052` even on
//! unpatched external `7z <= 26.02`.

use std::ffi::OsString;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use dm_platform::{
    RawMotw, apply_raw_motw, configure_command_process_group, read_origin_or_raw_motw,
};
use tokio_util::sync::CancellationToken;

use crate::archive::budget::{BombLimitError, ExtractBudget, ExtractLimits};
use crate::archive::sanitize::{SeenPaths, sanitize_member_path};
use crate::archive::{
    ArchiveError, ArchiveFormat, ExtractReport, ExtractRequest, StagingGuard,
    detect_single_top_dir, inspect_multivolume, move_tree_no_clobber, space,
};
use crate::sidecars::{SidecarKind, VerifiedSidecar};

/// Builds discrete `argv` elements for external `7z` or `unrar` invocation.
/// Never invokes a shell; always uses `-p-` when no password is supplied so
/// the subprocess never hangs waiting for stdin.
pub fn build_rar_args(
    kind: SidecarKind,
    archive_path: &Path,
    staging_dir: &Path,
    password: Option<&str>,
) -> Result<Vec<OsString>, ArchiveError> {
    let pw_flag = match password {
        Some(pw) if !pw.is_empty() => format!("-p{pw}"),
        _ => "-p-".to_owned(),
    };
    match kind {
        SidecarKind::SevenZip => Ok(vec![
            OsString::from("x"),
            OsString::from("-y"),
            OsString::from("-bd"),
            OsString::from(pw_flag),
            {
                let mut out_arg = OsString::from("-o");
                out_arg.push(staging_dir.as_os_str());
                out_arg
            },
            OsString::from("--"),
            archive_path.as_os_str().to_os_string(),
        ]),
        SidecarKind::Unrar => {
            let mut staging_slash = staging_dir.as_os_str().to_os_string();
            staging_slash.push(std::path::MAIN_SEPARATOR_STR);
            Ok(vec![
                OsString::from("x"),
                OsString::from("-y"),
                OsString::from(pw_flag),
                OsString::from("--"),
                archive_path.as_os_str().to_os_string(),
                staging_slash,
            ])
        }
        other => Err(ArchiveError::UnsupportedFormat(format!(
            "sidecar {other:?} cannot extract .rar archives"
        ))),
    }
}

/// Result summary produced by [`audit_staging_tree`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StagingAuditStats {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub motw_applied: u64,
}

/// Walks an entire staging tree produced by an untrusted external extractor and
/// fails closed on ANY symlink, hardlink (`nlink > 1`), FIFO, socket, device
/// node, reserved Windows name, BiDi spoof, `:`/ADS, case-insensitive duplicate,
/// or decompression-bomb overrun, while stripping Unix SUID/SGID/sticky bits and
/// applying OS MOTW to every regular file.
pub fn audit_staging_tree(
    staging_root: &Path,
    archive_size: u64,
    limits: ExtractLimits,
    motw: Option<&RawMotw>,
) -> Result<StagingAuditStats, ArchiveError> {
    let mut budget = ExtractBudget::new(archive_size, limits);
    let mut seen = SeenPaths::default();
    let mut stats = StagingAuditStats::default();
    let canonical_root = staging_root.canonicalize()?;

    audit_dir_recursive(
        &canonical_root,
        staging_root,
        staging_root,
        &mut budget,
        &mut seen,
        motw,
        &mut stats,
    )?;
    Ok(stats)
}

#[allow(clippy::too_many_arguments)]
fn audit_dir_recursive(
    canonical_root: &Path,
    staging_root: &Path,
    current_dir: &Path,
    budget: &mut ExtractBudget,
    seen: &mut SeenPaths,
    motw: Option<&RawMotw>,
    stats: &mut StagingAuditStats,
) -> Result<(), ArchiveError> {
    for entry in fs::read_dir(current_dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        let ftype = meta.file_type();

        if ftype.is_symlink() {
            return Err(ArchiveError::ForbiddenEntryType(
                path.to_string_lossy().into_owned(),
                "symlink emitted by external extractor",
            ));
        }

        let rel_raw = path.strip_prefix(staging_root).map_err(|_| {
            ArchiveError::InvalidPath(crate::archive::sanitize::MemberPathError::EscapesStaging)
        })?;
        let rel_str = rel_raw.to_string_lossy();
        let rel = sanitize_member_path(&rel_str)?;
        seen.record(&rel)?;
        budget.record_entry()?;

        if ftype.is_dir() {
            let canon = path.canonicalize()?;
            if !canon.starts_with(canonical_root) {
                return Err(ArchiveError::InvalidPath(
                    crate::archive::sanitize::MemberPathError::EscapesStaging,
                ));
            }
            stats.dirs = stats.dirs.saturating_add(1);
            audit_dir_recursive(
                canonical_root,
                staging_root,
                &path,
                budget,
                seen,
                motw,
                stats,
            )?;
        } else if ftype.is_file() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
                if meta.nlink() > 1 {
                    return Err(ArchiveError::ForbiddenEntryType(
                        path.to_string_lossy().into_owned(),
                        "hardlink emitted by external extractor",
                    ));
                }
                let cleaned_mode =
                    crate::archive::sanitize::sanitize_unix_file_mode(meta.permissions().mode());
                fs::set_permissions(&path, fs::Permissions::from_mode(cleaned_mode))?;
            }
            let len = meta.len();
            budget.record_bytes(len).map_err(ArchiveError::BombLimit)?;
            if let Some(m) = motw {
                apply_raw_motw(&path, m)?;
                stats.motw_applied = stats.motw_applied.saturating_add(1);
            }
            stats.files = stats.files.saturating_add(1);
            stats.bytes = stats.bytes.saturating_add(len);
        } else {
            return Err(ArchiveError::ForbiddenEntryType(
                path.to_string_lossy().into_owned(),
                "special node emitted by external extractor",
            ));
        }
    }
    Ok(())
}

/// Runs the extractor and stops it when `cancel` is cancelled.
fn run_cancellable(
    mut cmd: Command,
    cancel: Option<&CancellationToken>,
) -> Result<std::process::Output, ArchiveError> {
    let mut child = cmd.spawn()?;
    let mut pipe = child.stderr.take();
    // The pipe is drained while waiting, so a talkative extractor cannot block on it.
    let reader = std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(pipe) = pipe.as_mut() {
            let _ = pipe.by_ref().take(64 * 1024).read_to_end(&mut kept);
            let _ = std::io::copy(pipe, &mut std::io::sink());
        }
        kept
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if cancel.is_some_and(CancellationToken::is_cancelled) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(BombLimitError::Cancelled.into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok(std::process::Output {
        status,
        stdout: Vec::new(),
        stderr: reader.join().unwrap_or_default(),
    })
}

/// Extracts a `.rar` / `.part1.rar` archive using an explicitly verified
/// [`VerifiedSidecar`] (`SevenZip` or `Unrar`) and runs [`audit_staging_tree`]
/// before moving any extracted files out of staging.
pub fn extract_rar_with_sidecar(
    verified: &VerifiedSidecar,
    req: &ExtractRequest,
) -> Result<ExtractReport, ArchiveError> {
    if let Some(mv) = inspect_multivolume(&req.archive_path)
        && let Some(missing_part) = mv.missing_part
    {
        return Err(ArchiveError::IncompleteMultiVolume { missing_part });
    }
    let archive_meta = fs::metadata(&req.archive_path)?;
    let archive_size = archive_meta.len();
    let limits = req
        .limits
        .unwrap_or_else(|| ExtractLimits::for_archive_size(archive_size));
    space::check_free_space(req, ArchiveFormat::Rar)?;
    let motw = read_origin_or_raw_motw(&req.archive_path, req.origin_fallback.as_ref())?;

    let staging = StagingGuard::create_sibling(&req.dest_dir)?;
    let args = build_rar_args(
        verified.kind,
        &req.archive_path,
        staging.path(),
        req.password.as_deref(),
    )?;

    let mut cmd = Command::new(&verified.exe_path);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    configure_command_process_group(&mut cmd);

    let output = run_cancellable(cmd, req.cancel.as_ref())?;
    if !output.status.success() {
        let stderr_preview = String::from_utf8_lossy(&output.stderr);
        let lower = stderr_preview.to_ascii_lowercase();
        if lower.contains("wrong password") || lower.contains("password") {
            return Err(ArchiveError::InvalidPassword);
        }
        return Err(ArchiveError::Corrupt(format!(
            "external extractor exited with {}: {}",
            output.status,
            stderr_preview.chars().take(256).collect::<String>()
        )));
    }

    // Mandatory post-extraction audit (defeats CVE-2026-58052 even on unpatched 7z).
    let stats = audit_staging_tree(staging.path(), archive_size, limits, motw.as_ref())?;

    let (move_src, unwrapped_root) = match detect_single_top_dir(staging.path())? {
        Some((inner_path, name)) => (inner_path, Some(name)),
        None => (staging.path().to_path_buf(), None),
    };

    let canonical_dest_root = req.dest_dir.canonicalize()?;
    let mut extracted_paths: Vec<PathBuf> = Vec::new();
    move_tree_no_clobber(
        &canonical_dest_root,
        &move_src,
        &req.dest_dir,
        &mut extracted_paths,
    )?;

    let mut archive_deleted = false;
    if req.delete_archive_after_extract && (!req.require_checksum_verified || req.checksum_verified)
    {
        fs::remove_file(&req.archive_path)?;
        archive_deleted = true;
    }

    let _ = BombLimitError::MaxFileCount { limit: 0 };
    Ok(ExtractReport {
        format: ArchiveFormat::Rar,
        files_extracted: stats.files,
        dirs_created: stats.dirs,
        bytes_written: stats.bytes,
        motw_applied: stats.motw_applied,
        unwrapped_root,
        archive_deleted,
        extracted_paths,
    })
}
