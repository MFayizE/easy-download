use dm_protocol::ErrorCode;
use dm_protocol::v1::DownloadState;
use thiserror::Error;

/// Domain-level errors produced by pure `dm-core` orchestration and state logic.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("invalid download state transition: {from:?} -> {to:?}")]
    InvalidTransition {
        from: DownloadState,
        to: DownloadState,
    },

    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("invalid destination path or template: {0}")]
    InvalidPath(String),

    #[error("invalid routing rule `{name}`: {reason}")]
    InvalidRule { name: String, reason: String },

    #[error("remote file changed since pause: {0}")]
    RemoteFileChanged(String),

    #[error("refreshed URL does not match original file identity: {0}")]
    RefreshIdentityMismatch(String),

    #[error("local partial file corrupted: {0}")]
    LocalFileCorrupted(String),

    #[error("checksum mismatch: expected {expected}, computed {computed}")]
    ChecksumMismatch { expected: String, computed: String },

    #[error("network error: {0}")]
    Net(#[from] NetError),

    #[error("storage error: {0}")]
    Storage(#[from] StorageError),

    #[error("database error: {0}")]
    Db(#[from] DbError),
}

impl CoreError {
    pub const fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::InvalidTransition { .. } | Self::InvalidRule { .. } => ErrorCode::Conflict,
            Self::InvalidUrl(_) | Self::InvalidPath(_) => ErrorCode::InvalidUrl,
            Self::RemoteFileChanged(_) => ErrorCode::RemoteFileChanged,
            Self::RefreshIdentityMismatch(_) => ErrorCode::RefreshIdentityMismatch,
            Self::LocalFileCorrupted(_) | Self::ChecksumMismatch { .. } => {
                ErrorCode::LocalFileCorrupted
            }
            Self::Net(e) => e.to_error_code(),
            Self::Storage(e) => e.to_error_code(),
            Self::Db(e) => e.to_error_code(),
        }
    }

    pub const fn is_retryable(&self) -> bool {
        match self {
            Self::Net(e) => e.is_retryable(),
            Self::Storage(e) => e.is_retryable(),
            Self::Db(e) => e.is_retryable(),
            _ => false,
        }
    }
}

/// Network transport & protocol errors (`dm-net`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum NetError {
    #[error(
        "This address is in a private network, and downloads from there are not allowed. Details: {0}"
    )]
    SsrfBlocked(String),

    #[error("Downdeck cannot use this link. Details: {0}")]
    InvalidUrl(String),

    #[error("The link leads from address to address without end ({0} steps)")]
    TooManyRedirects(u8),

    #[error("The link leads in a circle")]
    RedirectLoop,

    #[error("The site switched from a secure to an insecure connection, so nothing was loaded")]
    InsecureDowngrade,

    #[error("The answer of the server is not valid: its headers are too large")]
    HeadersTooLarge,

    #[error("The answer of the server is larger than the allowed {max_bytes} bytes")]
    BodyTooLarge { max_bytes: usize },

    #[error("The identity of the server could not be checked, so nothing was loaded. Details: {0}")]
    Tls(String),

    #[error("The server was not found. Check the link and your internet connection. Details: {0}")]
    Dns(String),

    #[error("The link has expired, or the site wants you to sign in (HTTP {status})")]
    AuthExpired { status: u16 },

    /// The interface reads the site from this text.
    #[error("{site} asks for a name and a password, or does not accept the ones it got")]
    LoginNeeded { site: String },

    #[error(
        "The proxy asks for a name and a password, or does not accept the ones in the settings"
    )]
    ProxyLogin,

    #[error("The server is busy (HTTP {status})")]
    RateLimited {
        status: u16,
        retry_after_secs: Option<u64>,
    },

    #[error("{} (HTTP {status})", status_reason(*.status))]
    HttpStatus { status: u16 },

    #[error("The server does not answer. Details: {0}")]
    Timeout(String),

    #[error("The connection to the server was lost. Details: {0}")]
    Transport(String),

    #[error(
        "The VPN is not connected, and the kill switch allows no other connection. Details: {0}"
    )]
    VpnKillSwitchTriggered(String),

    #[error("operation cancelled")]
    Cancelled,
}

const fn status_reason(status: u16) -> &'static str {
    match status {
        404 | 410 => "The server does not have this file",
        500..=599 => "The server has a problem",
        _ => "The server refused the request",
    }
}

impl NetError {
    pub const fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::SsrfBlocked(_) => ErrorCode::SsrfBlocked,
            Self::InvalidUrl(_) | Self::InsecureDowngrade => ErrorCode::InvalidUrl,
            Self::AuthExpired { .. } | Self::LoginNeeded { .. } => ErrorCode::Unauthorized,
            Self::VpnKillSwitchTriggered(_) => ErrorCode::VpnKillSwitchTriggered,
            _ => ErrorCode::InternalError,
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Dns(_)
                | Self::RateLimited { .. }
                | Self::Timeout(_)
                | Self::Transport(_)
                | Self::HttpStatus {
                    status: 408 | 500 | 502 | 504
                }
        )
    }
}

/// Storage, coalescing buffer, filesystem & integrity errors (`dm-storage`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StorageError {
    #[error(
        "This drive cannot hold files over 4 GB, and the file has {size} bytes. Choose another drive"
    )]
    Fat32SizeLimit { size: u64 },

    #[error("The drive is full: {needed} bytes are needed, {available} bytes are free")]
    InsufficientDiskSpace { needed: u64, available: u64 },

    #[error("A file with this name is already there")]
    AlreadyExists,

    #[error("local file corrupted at block {block_index}")]
    CorruptedBlock { block_index: u64 },

    #[error("checksum mismatch: expected {expected}, computed {computed}")]
    ChecksumMismatch { expected: String, computed: String },

    #[error("failed to apply mandatory OS Mark-of-the-Web: {0}")]
    MotwFailed(String),

    #[error("storage I/O error: {0}")]
    Io(String),
}

impl StorageError {
    pub const fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::Fat32SizeLimit { .. } => ErrorCode::Fat32SizeLimit,
            Self::InsufficientDiskSpace { .. } => ErrorCode::InsufficientDiskSpace,
            Self::AlreadyExists => ErrorCode::Conflict,
            Self::CorruptedBlock { .. } | Self::ChecksumMismatch { .. } => {
                ErrorCode::LocalFileCorrupted
            }
            Self::MotwFailed(_) | Self::Io(_) => ErrorCode::InternalError,
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(self, Self::InsufficientDiskSpace { .. } | Self::Io(_))
    }
}

/// Persistence & SQLite WAL ledger errors (`dm-db`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DbError {
    #[error("download record not found: {0}")]
    NotFound(String),

    #[error("database conflict: {0}")]
    Conflict(String),

    #[error("database corruption detected: {0}")]
    Corrupted(String),

    #[error("database error: {0}")]
    Backend(String),
}

impl DbError {
    pub const fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::NotFound(_) => ErrorCode::NotFound,
            Self::Conflict(_) => ErrorCode::Conflict,
            Self::Corrupted(_) | Self::Backend(_) => ErrorCode::InternalError,
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(self, Self::Backend(_))
    }
}
