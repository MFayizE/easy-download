#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

//! Isolated OS-abstraction boundary for `EASY DOWNLOAD`.
//!
//! This is the ONLY crate in the workspace permitted to contain `unsafe` OS FFI.
//! Every `unsafe` block carries an explicit `// SAFETY:` proof.

pub mod error;
pub mod motw;
pub mod net;
pub mod paths;

#[cfg(windows)]
pub mod windows;

#[cfg(unix)]
mod unix_common;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "macos")]
pub mod macos;

use std::fs::File;
use std::path::Path;

pub use error::PlatformError;
pub use motw::{
    OriginMetadata, apply_motw, format_macos_quarantine, format_windows_zone_identifier,
};
pub use net::{NetworkInterface, bind_socket_to_interface};
pub use paths::{AppDirs, AppMode, resolve_app_dirs, unix_socket_path, windows_pipe_name};

/// Detected filesystem family for allocation and limit decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileSystemKind {
    Ntfs,
    Refs,
    Apfs,
    Ext4,
    Xfs,
    Btrfs,
    ExFat,
    Fat32,
    Tmpfs,
    Unknown,
}

/// Hard maximum file size on FAT32 (`4 GiB - 1` bytes).
pub const FAT32_MAX_FILE_SIZE: u64 = 4_294_967_295;

/// Probed volume capabilities for a target download directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub fs_kind: FileSystemKind,
    pub available_bytes: u64,
    pub max_file_size: Option<u64>,
    pub supports_sparse_or_prealloc: bool,
    pub supports_motw: bool,
}

/// Exclusive single-instance daemon lockfile guard (released automatically on `Drop`).
#[derive(Debug)]
pub struct SingleInstanceLock {
    #[cfg(windows)]
    _inner: windows::WindowsLock,
    #[cfg(unix)]
    _inner: unix_common::UnixLock,
}

impl SingleInstanceLock {
    /// Attempts to acquire an exclusive, non-blocking lock on `lock_path`.
    ///
    /// Returns [`PlatformError::LockHeld`] immediately if another live daemon
    /// holds the lock.
    pub fn try_acquire(lock_path: &Path) -> Result<Self, PlatformError> {
        #[cfg(windows)]
        {
            Ok(Self {
                _inner: windows::WindowsLock::try_acquire(lock_path)?,
            })
        }
        #[cfg(unix)]
        {
            Ok(Self {
                _inner: unix_common::UnixLock::try_acquire(lock_path)?,
            })
        }
    }
}

/// Probes volume filesystem type, free space, sparse/pre-alloc support, and MOTW support.
pub fn probe_volume(dir: &Path) -> Result<VolumeInfo, PlatformError> {
    #[cfg(windows)]
    {
        windows::probe_volume(dir)
    }
    #[cfg(target_os = "linux")]
    {
        linux::probe_volume(dir)
    }
    #[cfg(target_os = "macos")]
    {
        macos::probe_volume(dir)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = dir;
        Ok(VolumeInfo {
            fs_kind: FileSystemKind::Unknown,
            available_bytes: 0,
            max_file_size: None,
            supports_sparse_or_prealloc: false,
            supports_motw: false,
        })
    }
}

/// Prepares an `.edpart` file for positioned multi-segment writes without
/// blocking zero-fills on exFAT or privileged `SetFileValidData` calls.
pub fn prepare_partial_file(
    file: &File,
    total_len: u64,
    fs_kind: FileSystemKind,
) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::prepare_partial_file(file, total_len, fs_kind)
    }
    #[cfg(target_os = "linux")]
    {
        linux::prepare_partial_file(file, total_len, fs_kind)
    }
    #[cfg(target_os = "macos")]
    {
        macos::prepare_partial_file(file, total_len, fs_kind)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        let _ = (file, total_len, fs_kind);
        Ok(())
    }
}

/// Best-effort post-completion cleanup (e.g. clearing the Windows NTFS sparse
/// flag once 100% of bytes are populated).
pub fn finalize_partial_attributes(file: &File, fs_kind: FileSystemKind) {
    #[cfg(windows)]
    {
        windows::clear_sparse_flag_best_effort(file, fs_kind);
    }
    #[cfg(not(windows))]
    {
        let _ = (file, fs_kind);
    }
}

/// Atomically renames `src` to `dst` on the same volume **without** clobbering
/// an existing file or symlink at `dst` (TOCTOU-safe).
///
/// Returns [`PlatformError::AlreadyExists`] if `dst` already exists (including
/// a dangling or live symlink). On Windows, retries transient Defender
/// `ERROR_SHARING_VIOLATION` / `ERROR_ACCESS_DENIED` locks with bounded
/// exponential backoff (`25 ms..500 ms`, max `5 s`).
pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::rename_noreplace(src, dst)
    }
    #[cfg(target_os = "linux")]
    {
        linux::rename_noreplace(src, dst)
    }
    #[cfg(target_os = "macos")]
    {
        macos::rename_noreplace(src, dst)
    }
    #[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
    {
        Err(PlatformError::Unsupported(format!(
            "rename_noreplace unsupported for {} -> {}",
            src.display(),
            dst.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn single_instance_lock_blocks_second_acquire_until_dropped() {
        let dir = TempDir::new().expect("tempdir");
        let lock_path = dir.path().join("daemon.lock");

        let lock1 = SingleInstanceLock::try_acquire(&lock_path).expect("first lock succeeds");
        let second = SingleInstanceLock::try_acquire(&lock_path);
        assert!(
            matches!(second, Err(PlatformError::LockHeld)),
            "expected LockHeld, got {second:?}"
        );

        drop(lock1);

        let lock2 = SingleInstanceLock::try_acquire(&lock_path)
            .expect("lock succeeds after first guard is dropped");
        drop(lock2);
    }

    #[test]
    fn probe_volume_returns_valid_info_for_temp_dir() {
        let dir = TempDir::new().expect("tempdir");
        let info = probe_volume(dir.path()).expect("probe_volume should succeed");
        assert!(info.available_bytes > 0);
        #[cfg(windows)]
        assert_ne!(info.fs_kind, FileSystemKind::Unknown);
    }

    #[test]
    fn rename_noreplace_succeeds_for_fresh_target_and_rejects_existing_file() {
        let dir = TempDir::new().expect("tempdir");
        let src = dir.path().join("sample.bin.edpart");
        let dst = dir.path().join("sample.bin");
        fs::write(&src, b"payload").expect("write src");

        rename_noreplace(&src, &dst).expect("fresh rename succeeds");
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).expect("read dst"), b"payload");

        let src2 = dir.path().join("second.bin.edpart");
        fs::write(&src2, b"new-payload").expect("write src2");
        let err = rename_noreplace(&src2, &dst);
        assert!(
            matches!(err, Err(PlatformError::AlreadyExists)),
            "expected AlreadyExists, got {err:?}"
        );
        assert!(src2.exists(), "source must remain intact on collision");
        assert_eq!(
            fs::read(&dst).expect("read dst unchanged"),
            b"payload",
            "existing destination must not be clobbered"
        );
    }

    #[test]
    fn rename_noreplace_never_clobbers_symlink_target() {
        let dir = TempDir::new().expect("tempdir");
        let victim = dir.path().join("victim.txt");
        let link = dir.path().join("target.bin");
        let src = dir.path().join("incoming.bin.edpart");
        fs::write(&victim, b"do-not-touch").expect("write victim");
        fs::write(&src, b"attacker-bytes").expect("write src");

        #[cfg(unix)]
        let symlink_res = std::os::unix::fs::symlink(&victim, &link);
        #[cfg(windows)]
        let symlink_res = std::os::windows::fs::symlink_file(&victim, &link);

        // On Windows without Developer Mode / SeCreateSymbolicLinkPrivilege,
        // creating a symlink returns OS error 1314; skip gracefully only then.
        if let Err(err) = symlink_res {
            #[cfg(windows)]
            if err.raw_os_error() == Some(1314) {
                return;
            }
            panic!("failed to create test symlink: {err}");
        }

        let res = rename_noreplace(&src, &link);
        assert!(
            matches!(res, Err(PlatformError::AlreadyExists)),
            "expected AlreadyExists on symlink target, got {res:?}"
        );
        assert_eq!(
            fs::read(&victim).expect("read victim"),
            b"do-not-touch",
            "symlink target must never be clobbered"
        );
    }

    #[test]
    fn prepare_and_finalize_partial_file_works_unprivileged() {
        let dir = TempDir::new().expect("tempdir");
        let info = probe_volume(dir.path()).expect("probe");
        let part = dir.path().join("test.bin.edpart");
        let file = fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(true)
            .open(&part)
            .expect("open partial");

        prepare_partial_file(&file, 2 * 1024 * 1024, info.fs_kind)
            .expect("unprivileged prepare_partial_file succeeds");
        finalize_partial_attributes(&file, info.fs_kind);
        assert!(part.exists());
    }
}
