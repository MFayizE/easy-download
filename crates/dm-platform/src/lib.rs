#![allow(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

//! Isolated OS-abstraction boundary for `Downdeck`.
//!
//! This is the ONLY crate in the workspace permitted to contain `unsafe` OS FFI.
//! Every `unsafe` block carries an explicit `// SAFETY:` proof.

pub mod acl_check;
pub mod awake;
pub mod error;
#[cfg(feature = "metered")]
pub mod metered;
pub mod motw;
pub mod net;
pub mod paths;
pub mod process;
pub mod startup;
pub mod trash;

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

pub use awake::StayAwake;
pub use error::PlatformError;
pub use motw::{
    OriginMetadata, RawMotw, apply_motw, apply_raw_motw, ensure_windows_internet_zone,
    format_macos_quarantine, format_windows_zone_identifier, read_origin_or_raw_motw,
    strip_macos_user_approved_bit,
};
pub use net::{
    NetworkBindingPolicy, NetworkInterface, NetworkInterfaceInfo, bind_raw_socket_to_interface,
    bind_socket_to_interface, is_interface_up, list_network_interfaces, local_bind_addr,
    resolve_interface_indices, windows_ipv4_unicast_if_value, windows_ipv6_unicast_if_value,
};
pub use paths::{
    AppDirs, AppMode, PORTABLE_ENV_VAR, PORTABLE_MARKER_FILE, WINDOWS_DATA_DIR_NAME,
    resolve_app_dirs, resolve_app_dirs_with_env, unix_socket_path, user_downloads_dir,
    windows_pipe_name,
};
pub use process::{
    ProcessTreeGuard, SystemPowerAction, configure_command_process_group, parent_programs,
    trigger_system_power_action,
};

pub use trash::move_to_trash;

/// Returns the current local wall-clock `(day_of_week, hour)` using OS timezone/DST rules
/// (`GetLocalTime` on Windows, `localtime_r` on Unix — zero new crates).
/// `day_of_week` is `0 = Monday .. 6 = Sunday`, and `hour` is `0..=23`.
#[must_use]
pub fn local_weekday_hour() -> (u8, u8) {
    #[cfg(windows)]
    {
        windows::local_weekday_hour()
    }
    #[cfg(unix)]
    {
        unix_common::local_weekday_hour()
    }
}

/// Opt-in best-effort OS fullscreen / meeting detector (disabled by default).
///
/// Platform caveats:
/// - **Linux Wayland:** compositors do not expose active fullscreen window state to clients;
///   this always returns `false` unless X11/portal support is explicitly opted in.
/// - **macOS:** querying other apps' fullscreen state requires explicit user permission
///   (Accessibility / Screen Recording); this stub returns `false` without prompting.
/// - **Windows:** intentionally returns `false` by default (zero active-window probing).
#[must_use]
pub const fn is_fullscreen_or_meeting_active() -> bool {
    false
}
#[cfg(unix)]
pub use unix_common::current_euid;
#[cfg(windows)]
pub use windows::{
    hkcu_delete_subkey, hkcu_get_default_string, hkcu_set_default_string, is_foreground_window,
    is_owned_by_current_user, raise_without_focus,
};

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

/// Whether two existing folders lie on one volume, so that a rename can move a file between them.
pub fn same_volume(a: &Path, b: &Path) -> Result<bool, PlatformError> {
    #[cfg(windows)]
    {
        windows::same_volume(a, b)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(std::fs::metadata(a)?.dev() == std::fs::metadata(b)?.dev())
    }
}

/// What the file takes on its volume. Less than its length while it still has holes.
pub fn allocated_size(path: &Path) -> Result<u64, PlatformError> {
    #[cfg(windows)]
    {
        windows::allocated_size(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(std::fs::metadata(path)?.blocks().saturating_mul(512))
    }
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

/// Whether this process may create files in the existing folder `dir`. Nothing is written.
#[must_use]
pub fn folder_is_writable(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// The right to create a file in a directory.
        const FILE_ADD_FILE: u32 = 0x2;
        /// Needed to open a directory.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .access_mode(FILE_ADD_FILE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .is_ok()
    }
    #[cfg(unix)]
    {
        unix_common::may_create_files_in(dir)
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

/// Prepares a `.ddpart` file for positioned multi-segment writes without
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

/// Atomically renames `src` to `dst`, replacing `dst` if it exists (used ONLY
/// when `overwrite_existing == true`).
pub fn rename_replace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::rename_replace(src, dst)
    }
    #[cfg(unix)]
    {
        std::fs::rename(src, dst)?;
        Ok(())
    }
}

/// Writes `buf` completely at byte `offset` in `file`.
///
/// On Windows, callers MUST confine each `File` handle strictly to a single
/// owner thread because `FileExt::seek_write` mutates the OS file pointer.
pub fn write_all_at_offset(file: &File, mut offset: u64, mut buf: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt as _;
        file.write_all_at(buf, offset)?;
        let _ = &mut offset;
        let _ = &mut buf;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt as _;
        while !buf.is_empty() {
            let written = file.seek_write(buf, offset)?;
            if written == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "seek_write returned 0 bytes",
                ));
            }
            buf = &buf[written..];
            offset = offset.saturating_add(written as u64);
        }
        Ok(())
    }
}

/// Reads up to `buf.len()` bytes starting at byte `offset` in `file`, looping
/// across short reads until `buf` is filled or EOF is reached.
pub fn read_at_offset(file: &File, mut offset: u64, mut buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0usize;
    while !buf.is_empty() {
        #[cfg(unix)]
        let n = {
            use std::os::unix::fs::FileExt as _;
            file.read_at(buf, offset)?
        };
        #[cfg(windows)]
        let n = {
            use std::os::windows::fs::FileExt as _;
            file.seek_read(buf, offset)?
        };
        if n == 0 {
            break;
        }
        total += n;
        offset = offset.saturating_add(n as u64);
        buf = &mut buf[n..];
    }
    Ok(total)
}

/// Returns `true` iff `path` is readable only by the current user (plus the OS administrators):
/// Unix `mode & 0o077 == 0`; Windows DACL contains only the current-user SID, `SYSTEM`,
/// `Administrators`, `Owner Rights`/`Creator Owner` allow entries. Used to refuse TLS private
/// keys that other local accounts could read (fail closed on any error).
pub fn file_is_owner_only(path: &Path) -> Result<bool, PlatformError> {
    #[cfg(windows)]
    {
        windows::file_is_owner_only(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = std::fs::metadata(path)?;
        Ok(meta.is_file() && meta.permissions().mode().trailing_zeros() >= 6)
    }
}

/// Atomically writes a secret runtime file (such as `daemon.token`) with
/// strict current-user-only permissions (`0600` inside `0700` dir on Unix;
/// explicit current-user SID DACL on Windows).
pub fn write_secret_file_user_only(path: &Path, content: &[u8]) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::write_secret_file_user_only(path, content)
    }
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};

        if let Some(parent) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
        let tmp_path = path.with_extension("token.tmp");
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp_path, path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
}

/// Creates one new directory only the current user can open: mode `0700` on Unix, a protected
/// current-user-only DACL on Windows. Fails if `path` already exists.
pub fn create_private_dir(path: &Path) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::create_private_dir(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(0o700).create(path)?;
        Ok(())
    }
}

/// Ensures the parent directory of a Unix Domain Socket exists with `0700`
/// permissions (no-op on Windows).
pub fn ensure_private_socket_dir(sock_path: &Path) -> Result<(), PlatformError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};

        if let Some(parent) = sock_path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = sock_path;
        Ok(())
    }
}

/// Spawns a detached background daemon process without inheriting the caller's
/// stdin/stdout/stderr pipe handles (critical on Windows where `Command::spawn`
/// sets `bInheritHandles = TRUE`).
pub fn spawn_detached_background(
    exe: &Path,
    args: &[std::ffi::OsString],
) -> Result<(), PlatformError> {
    #[cfg(windows)]
    {
        windows::spawn_detached_background(exe, args)
    }
    #[cfg(unix)]
    {
        use std::process::{Command, Stdio};
        let _child = Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}

/// Restricts a bound Unix Domain Socket file to `0600` (no-op on Windows).
pub fn restrict_unix_socket_mode(sock_path: &Path) -> Result<(), PlatformError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = sock_path;
        Ok(())
    }
}

/// Calls `fsync()` on the parent directory of `path` on Unix so atomic rename
/// directory entries are durable across sudden power loss.
pub fn sync_parent_dir(path: &Path) -> Result<(), PlatformError> {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            let dir = File::open(parent)?;
            dir.sync_all()?;
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        let _ = path;
        Ok(())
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
    fn a_file_with_a_hole_takes_less_than_its_length() {
        const MIB: u64 = 1024 * 1024;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("part.bin");
        let file = std::fs::File::create(&path).expect("create");
        let volume = probe_volume(dir.path()).expect("probe");
        #[cfg(windows)]
        prepare_partial_file(&file, 64 * MIB, volume.fs_kind).expect("prepare");
        #[cfg(unix)]
        file.set_len(64 * MIB).expect("length");
        write_all_at_offset(&file, 0, &vec![7; 1024 * 1024]).expect("write");
        file.sync_all().expect("sync");
        let taken = allocated_size(&path).expect("size");
        assert!(taken >= MIB, "{taken}");
        if volume.supports_sparse_or_prealloc {
            assert!(taken < 32 * MIB, "{taken}");
        }
        assert!(allocated_size(&dir.path().join("none")).is_err());
    }

    #[test]
    fn folders_of_one_volume_are_known() {
        let dir = tempfile::tempdir().expect("tempdir");
        let inner = dir.path().join("inner");
        std::fs::create_dir(&inner).expect("folder");
        assert!(same_volume(dir.path(), &inner).expect("volumes"));
        assert!(same_volume(dir.path(), &dir.path().join("none")).is_err() || cfg!(windows));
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
        let src = dir.path().join("sample.bin.ddpart");
        let dst = dir.path().join("sample.bin");
        fs::write(&src, b"payload").expect("write src");

        rename_noreplace(&src, &dst).expect("fresh rename succeeds");
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).expect("read dst"), b"payload");

        let src2 = dir.path().join("second.bin.ddpart");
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
        let src = dir.path().join("incoming.bin.ddpart");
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
        let part = dir.path().join("test.bin.ddpart");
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

    #[test]
    fn local_weekday_hour_returns_valid_ranges() {
        let (dow, hour) = local_weekday_hour();
        assert!(dow <= 6, "day_of_week out of 0..=6 range: {dow}");
        assert!(hour <= 23, "hour out of 0..=23 range: {hour}");
    }
}
