use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::os::unix::io::AsRawFd as _;
use std::path::Path;

use crate::error::PlatformError;
use crate::motw::{OriginMetadata, format_macos_quarantine};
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

    // SAFETY: `f_fstypename` is a NUL-terminated fixed-size C array populated by `statfs`.
    let fs_name = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) }
        .to_string_lossy()
        .to_ascii_lowercase();

    let fs_kind = match fs_name.as_str() {
        "apfs" => FileSystemKind::Apfs,
        "exfat" => FileSystemKind::ExFat,
        "msdos" => FileSystemKind::Fat32,
        _ => FileSystemKind::Unknown,
    };

    #[allow(clippy::unnecessary_cast)]
    let available_bytes = (stat.f_bavail as u64).saturating_mul(stat.f_bsize as u64);

    let (max_file_size, supports_sparse_or_prealloc, supports_motw) = match fs_kind {
        FileSystemKind::Apfs => (None, true, true),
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
    if fs_kind == FileSystemKind::Apfs {
        let len = i64::try_from(total_len)
            .map_err(|_| PlatformError::InvalidInput("file length exceeds i64".to_owned()))?;
        let mut store = libc::fstore_t {
            fst_flags: libc::F_ALLOCATECONTIG,
            fst_posmode: libc::F_PEOFPOSMODE,
            fst_offset: 0,
            fst_length: len,
            fst_bytesalloc: 0,
        };
        // SAFETY: `file.as_raw_fd()` is valid and `store` matches `F_PREALLOCATE` ABI.
        let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &raw mut store) };
        if rc != 0 {
            store.fst_flags = libc::F_ALLOCATEALL;
            // SAFETY: Fallback non-contiguous pre-allocation on APFS.
            let _ = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PREALLOCATE, &raw mut store) };
        }
        file.set_len(total_len)?;
    }
    Ok(())
}

pub fn write_quarantine_xattr(path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
    let c_path = path_to_cstring(path)?;
    let value = format_macos_quarantine(meta);

    // SAFETY: `c_path` and attribute name are valid NUL-terminated C strings;
    // `value` buffer and length match the live string.
    let rc = unsafe {
        libc::setxattr(
            c_path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            value.as_ptr().cast::<libc::c_void>(),
            value.len(),
            0,
            0,
        )
    };
    if rc != 0 {
        return Err(PlatformError::Io(io::Error::last_os_error()));
    }
    Ok(())
}

pub fn rename_noreplace(src: &Path, dst: &Path) -> Result<(), PlatformError> {
    let c_src = path_to_cstring(src)?;
    let c_dst = path_to_cstring(dst)?;

    // SAFETY: `renamex_np` with valid NUL-terminated paths and `RENAME_EXCL`
    // atomically fails with `EEXIST` if `dst` already exists (including symlinks).
    let rc = unsafe { libc::renamex_np(c_src.as_ptr(), c_dst.as_ptr(), libc::RENAME_EXCL) };
    if rc != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EEXIST) {
            return Err(PlatformError::AlreadyExists);
        }
        return Err(PlatformError::Io(err));
    }
    Ok(())
}
