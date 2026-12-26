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

pub fn read_quarantine_xattr(path: &Path) -> Result<Option<Vec<u8>>, PlatformError> {
    let c_path = path_to_cstring(path)?;
    // SAFETY: Query length of `com.apple.quarantine` with null buffer and valid C strings.
    let len = unsafe {
        libc::getxattr(
            c_path.as_ptr(),
            c"com.apple.quarantine".as_ptr(),
            std::ptr::null_mut(),
            0,
            0,
            0,
        )
    };
    if len < 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOATTR | libc::ENOTSUP | libc::EOPNOTSUPP)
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
            c"com.apple.quarantine".as_ptr(),
            buf.as_mut_ptr().cast::<libc::c_void>(),
            size,
            0,
            0,
        )
    };
    if read < 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOATTR | libc::ENOTSUP | libc::EOPNOTSUPP)
        ) {
            return Ok(None);
        }
        return Err(PlatformError::Io(err));
    }
    let n = usize::try_from(read).unwrap_or(0).min(buf.len());
    buf.truncate(n);
    Ok(if buf.is_empty() { None } else { Some(buf) })
}

pub fn write_raw_quarantine_xattr(path: &Path, value: &[u8]) -> Result<(), PlatformError> {
    let c_path = path_to_cstring(path)?;
    // SAFETY: `c_path` and attribute name are valid NUL-terminated C strings;
    // `value` buffer and length match the live slice.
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
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::ENOTSUP | libc::EOPNOTSUPP)) {
            return Ok(());
        }
        return Err(PlatformError::Io(err));
    }
    Ok(())
}

pub fn write_quarantine_xattr(path: &Path, meta: &OriginMetadata) -> Result<(), PlatformError> {
    let value = format_macos_quarantine(meta);
    write_raw_quarantine_xattr(path, value.as_bytes())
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

/// The path of the program that the process runs.
pub fn program_of(process: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt as _;

    let pid = libc::c_int::try_from(process).ok()?;
    // `PROC_PIDPATHINFO_MAXSIZE`
    let mut buf = [0u8; 4096];
    // SAFETY: `buf` is writable for the size that is passed.
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast::<libc::c_void>(), 4096) };
    let path = buf.get(..usize::try_from(len).ok()?)?;
    (!path.is_empty()).then(|| std::ffi::OsStr::from_bytes(path).into())
}

// SAFETY: the signatures of `objc/runtime.h`. `objc_msgSend` is cast to the type of each method
// before it is called, as the runtime demands.
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const libc::c_char) -> *mut libc::c_void;
    fn sel_registerName(name: *const libc::c_char) -> *mut libc::c_void;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut libc::c_void;
    fn objc_autoreleasePoolPop(pool: *mut libc::c_void);
}
#[link(name = "Foundation", kind = "framework")]
unsafe extern "C" {}

/// `-[NSFileManager trashItemAtURL:resultingItemURL:error:]`
pub fn move_to_trash(path: &Path) -> Result<(), PlatformError> {
    type Object = *mut libc::c_void;
    type Get = unsafe extern "C" fn(Object, Object) -> Object;
    type GetNumber = unsafe extern "C" fn(Object, Object) -> isize;
    type MakeUrl =
        unsafe extern "C" fn(Object, Object, *const libc::c_char, bool, Object) -> Object;
    type Trash = unsafe extern "C" fn(Object, Object, Object, *mut Object, *mut Object) -> bool;
    const NO_TRASH: isize = 3328; // NSFeatureUnsupportedError

    let is_dir = std::fs::symlink_metadata(path)?.is_dir();
    let file = path_to_cstring(path)?;
    let send: unsafe extern "C" fn() = objc_msgSend;
    // SAFETY: the classes and methods exist since macOS 10.8, and each cast has the signature of
    // the method that is called. Objects are used only while the pool holds them, `file` lives
    // until the end, and a null result is not used.
    let code = unsafe {
        let pool = objc_autoreleasePoolPush();
        let get: Get = std::mem::transmute(send);
        let get_number: GetNumber = std::mem::transmute(send);
        let make_url: MakeUrl = std::mem::transmute(send);
        let trash: Trash = std::mem::transmute(send);
        let manager = get(
            objc_getClass(c"NSFileManager".as_ptr()),
            sel_registerName(c"defaultManager".as_ptr()),
        );
        let url = make_url(
            objc_getClass(c"NSURL".as_ptr()),
            sel_registerName(
                c"fileURLWithFileSystemRepresentation:isDirectory:relativeToURL:".as_ptr(),
            ),
            file.as_ptr(),
            is_dir,
            std::ptr::null_mut(),
        );
        let mut error: Object = std::ptr::null_mut();
        let done = !url.is_null()
            && trash(
                manager,
                sel_registerName(c"trashItemAtURL:resultingItemURL:error:".as_ptr()),
                url,
                std::ptr::null_mut(),
                &raw mut error,
            );
        let code = if done {
            0
        } else if error.is_null() {
            -1
        } else {
            get_number(error, sel_registerName(c"code".as_ptr()))
        };
        objc_autoreleasePoolPop(pool);
        code
    };
    match code {
        0 => Ok(()),
        NO_TRASH => Err(PlatformError::Unsupported("recycle bin".to_owned())),
        code => Err(io::Error::other(format!("trashItemAtURL: error {code}")).into()),
    }
}
