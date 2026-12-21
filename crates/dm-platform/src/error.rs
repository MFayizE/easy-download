use std::io;

use thiserror::Error;

/// Errors returned by OS-level primitives in `dm-platform`.
#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("destination already exists")]
    AlreadyExists,

    #[error("single-instance daemon lock is already held by another process")]
    LockHeld,

    #[error("invalid platform input: {0}")]
    InvalidInput(String),

    #[error("unsupported platform operation: {0}")]
    Unsupported(String),

    #[error("platform resource not found: {0}")]
    NotFound(String),

    #[error("Win32 call `{context}` failed with error code {code}")]
    Win32 { code: u32, context: &'static str },

    #[error("OS I/O error: {0}")]
    Io(#[from] io::Error),
}
