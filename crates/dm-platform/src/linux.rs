use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::unix::io::AsRawFd as _;
use std::path::Path;

use crate::error::PlatformError;
use crate::motw::{OriginMetadata, sanitize_origin_url};
use crate::unix_common::path_to_cstring;
use crate::{FAT32_MAX_FILE_SIZE, FileSystemKind, VolumeInfo};

pub fn probe_volume(dir: &Path) -> Result<VolumeInfo, PlatformError> {
    let c_path = path_to_cstring(dir)?;
    // SAFETY: `libc::statfs` is a plain C POD struct; zero-init is valid prior to `statfs`.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is a valid NUL-terminated path; `stat` is valid stack memory.
    let rc = unsafe { libc::statfs(c_path.as_ptr(), &raw mut stat) };
    if rc != 0 {
        return Err(PlatformError::Io(io::Error::last_os_error()));
    }

    #[allow(clippy::unnecessary_cast)]
    let f_type = stat.f_type as i64;
    let fs_kind = match f_type {
        0xEF53 => FileSystemKind::Ext4,
        0x5846_5342 => FileSystemKind::Xfs,
        0x9123_683E => FileSystemKind::Btrfs,
        0x2011_BAB0 => FileSystemKind::ExFat,
        0x4D44 => FileSystemKind::Fat32,
        0x0102_1994 => FileSystemKind::Tmpfs,
        _ => FileSystemKind::Unknown,
    };

    #[allow(clippy::unnecessary_cast, clippy::cast_sign_loss)]
    let available_bytes = (stat.f_bavail as u64).saturating_mul(stat.f_bsize as u64);

    let (max_file_size, supports_sparse_or_prealloc, supports_motw) = match fs_kind {
        FileSystemKind::Ext4 | FileSystemKind::Xfs | FileSystemKind::Btrfs => (None, true, true),
        FileSystemKind::Fat32 => (Some(FAT32_MAX_FILE_SIZE), false, false),
        FileSystemKind::ExFat => (None, false, false),
        _ => (None, false, true),
    };

    Ok(VolumeInfo {
        fs_kind,
        available_bytes,
        max_file_size,
        supports_sparse_or_prealloc,
        supports_motw,
    })
}

pub fn prepare_partial_file(
    file: &File,
    total_len: u64,
    fs_kind: FileSystemKind,
) -> Result<(), PlatformError> {
    if matches!(
        fs_kind,
        FileSystemKind::Ext4 | FileSystemKind::Xfs | FileSystemKind::Btrfs
    ) {
        let len = i64::try_from(total_len)
            .map_err(|_| PlatformError::InvalidInput("file length exceeds i64".to_owned()))?;
        // SAFETY: `file.as_raw_fd()` is a valid open fd; `fallocate(fd, 0, 0, len)`
        // reserves extents atomically without zero-filling user space.
        let rc = unsafe { libc::fallocate(file.as_raw_fd(), 0, 0, len) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EOPNOTSUPP) {
                return Err(PlatformError::Io(err));
            }
        }
    }
    Ok(())
}

pub fn read_xdg_origin_xattr(
    path: &Path,
) -> Result<Option<(Vec<u8>, Option<Vec<u8>>)>, PlatformError> {
    let c_path = path_to_cstring(path)?;
    let Some(origin) = get_xattr_best_effort(&c_path, c"user.xdg.origin.url")? else {
        return Ok(None);
    };
    let referrer = get_xattr_best_effort(&c_path, c"user.xdg.referrer.url")?;
    Ok(Some((origin, referrer)))
}

pub fn write_raw_xdg_origin_xattr(
    path: &Path,
    origin_url: &[u8],
    referrer_url: Option<&[u8]>,
) -> Result<(), PlatformError> {
    let c_path = path_to_cstring(path)?;
    set_xattr_best_effort(&c_path, c"user.xdg.origin.url", origin_url)?;
    if let Some(ref_bytes) = referrer_url {
        set_xattr_best_effort(&c_path, c"user.xdg.referrer.url", ref_bytes)?;
    }
    Ok(())
}

fn get_xattr_best_effort(
    c_path: &CString,
    name: &std::ffi::CStr,
) -> Result<Option<Vec<u8>>, PlatformError> {
    // SAFETY: `c_path` and `name` are NUL-terminated C strings; null buffer queries length.
    let len = unsafe { libc::getxattr(c_path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
    if len < 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENODATA | libc::EOPNOTSUPP | libc::ENOTSUP)
        ) {
            return Ok(None);
        }
        return Err(PlatformError::Io(err));
    }
    if len == 0 {
        return Ok(None);
    }
    let size = usize::try_from(len)
        .unwrap_or(crate::motw::MAX_RAW_MOTW_BYTES)
        .min(crate::motw::MAX_RAW_MOTW_BYTES);
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is allocated with `size` bytes matching the length passed to `getxattr`.
    let read = unsafe {
        libc::getxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            buf.as_mut_ptr().cast::<libc::c_void>(),
            size,
        )
    };
    if read < 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENODATA | libc::EOPNOTSUPP | libc::ENOTSUP)
        ) {
            return Ok(None);
        }
        return Err(PlatformError::Io(err));
    }
    let n = usize::try_from(read).unwrap_or(0).min(buf.len());
    buf.truncate(n);
    Ok(if buf.is_empty() { None } else { Some(buf) })
}

pub fn write_xdg_origin_xattr(path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
    let c_path = path_to_cstring(path)?;
    if let Some(clean_host) = sanitize_origin_url(&meta.host_url) {
        set_xattr_best_effort(&c_path, c"user.xdg.origin.url", clean_host.as_bytes())?;
    }
    if let Some(ref raw_ref) = meta.referrer_url
        && let Some(clean_ref) = sanitize_origin_url(raw_ref)
    {
        set_xattr_best_effort(&c_path, c"user.xdg.referrer.url", clean_ref.as_bytes())?;
    }
    Ok(())
}

fn set_xattr_best_effort(
    c_path: &CString,
    name: &std::ffi::CStr,
    value: &[u8],
) -> Result<(), PlatformError> {
    // SAFETY: `c_path` and `name` are NUL-terminated C strings; `value` pointer
    // and length match the live slice.
    let rc = unsafe {
        libc::setxattr(
            c_path.as_ptr(),
            name.as_ptr(),
            value.as_ptr().cast::<libc::c_void>(),
            value.len(),
            0,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EOPNOTSUPP) {
            return Ok(());
        }
        return Err(PlatformError::Io(err));
    }
    Ok(())
}

pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    let c_src = path_to_cstring(src)?;
    let c_dst = path_to_cstring(dst)?;

    // SAFETY: `SYS_renameat2` with `AT_FDCWD` and valid NUL-terminated paths
    // plus `RENAME_NOREPLACE` atomically fails with `EEXIST` if `dst` exists.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            c_src.as_ptr(),
            libc::AT_FDCWD,
            c_dst.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            return Err(PlatformError::AlreadyExists);
        }
        return Err(PlatformError::Io(err));
    }
    Ok(())
}
