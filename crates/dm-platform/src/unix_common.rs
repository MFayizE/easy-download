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

/// Returns the effective user ID of the current Unix process.
pub fn current_euid() -> u32 {
    // SAFETY: `geteuid()` takes no arguments and cannot fail.
    unsafe { libc::geteuid() }
}
