use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::io::AsRawFd as _;
use std::path::Path;

use crate::error::PlatformError;

/// Exclusive Unix lockfile guard using `flock(LOCK_EX | LOCK_NB)`.
#[derive(Debug)]
pub struct UnixLock {
    file: File,
}

impl UnixLock {
    pub fn try_acquire(lock_path: &Path) -> Result<Self, PlatformError> {
        if let Some(parent) = lock_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(lock_path)?;

        // SAFETY: `file.as_raw_fd()` is a valid open descriptor owned by `file`.
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(PlatformError::LockHeld);
            }
            return Err(PlatformError::Io(err));
        }

        Ok(Self { file })
    }
}

impl Drop for UnixLock {
    fn drop(&mut self) {
        // SAFETY: `self.file` remains open until after `flock(LOCK_UN)` returns.
        unsafe {
            let _ = libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub fn path_to_cstring(path: &Path) -> Result<CString, PlatformError> {
    CString::new(path.as_os_str().as_bytes())
        .map_err(|_| PlatformError::InvalidInput("Unix path contains embedded NUL".to_owned()))
}

/// Whether the current user may add files to `dir`; `false` for a read-only file system.
pub fn may_create_files_in(dir: &Path) -> bool {
    let Ok(path) = path_to_cstring(dir) else {
        return false;
    };
    // SAFETY: `path` is a NUL-terminated string that outlives the call, which only reads it.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// Returns the effective user ID of the current Unix process.
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid()` takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

/// Returns current local wall-clock `(day_of_week, hour)` where
/// `day_of_week` is `0 = Monday .. 6 = Sunday` and `hour` is `0..=23`.
/// Automatically respects OS timezone and DST rules via thread-safe `localtime_r`.
pub fn local_weekday_hour() -> (u8, u8) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let t: libc::time_t = secs;
    // SAFETY: `libc::tm` is a C POD struct where all-zero bytes are valid for `localtime_r` input.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `t` and `tm` are valid aligned stack pointers; `localtime_r` is thread-safe.
    let res = unsafe { libc::localtime_r(&raw const t, &raw mut tm) };
    if res.is_null() {
        return (0, 0);
    }
    // POSIX `tm_wday` is 0=Sunday..6=Saturday -> map to 0=Monday..6=Sunday.
    let dow = u8::try_from((tm.tm_wday + 6).rem_euclid(7)).unwrap_or(0);
    let hour = u8::try_from(tm.tm_hour.rem_euclid(24)).unwrap_or(0);
    (dow, hour)
}
