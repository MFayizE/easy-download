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
    #[error("SSRF policy blocked target address: {0}")]
    SsrfBlocked(String),

    #[error("invalid URL or disallowed scheme: {0}")]
    InvalidUrl(String),

    #[error("redirect limit exceeded ({0} hops)")]
    TooManyRedirects(u8),

    #[error("redirect cycle detected")]
    RedirectLoop,

    #[error("HTTPS to HTTP downgrade blocked")]
    InsecureDowngrade,

    #[error("HTTP response headers exceeded safety bound")]
    HeadersTooLarge,

    #[error("TLS handshake or certificate verification failed: {0}")]
    Tls(String),

    #[error("DNS resolution failed: {0}")]
    Dns(String),

    #[error("authentication or signed URL expired (HTTP {status})")]
    AuthExpired { status: u16 },

    #[error("server rate-limited request (HTTP {status})")]
    RateLimited {
        status: u16,
        retry_after_secs: Option<u64>,
    },

    #[error("unexpected HTTP status {status}")]
    HttpStatus { status: u16 },

    #[error("connection timeout or stalled transfer: {0}")]
    Timeout(String),

    #[error("transport I/O error: {0}")]
    Transport(String),

    #[error("VPN kill-switch blocked outbound dial: {0}")]
    VpnKillSwitchTriggered(String),

    #[error("operation cancelled")]
    Cancelled,
}

impl NetError {
    pub const fn to_error_code(&self) -> ErrorCode {
        match self {
            Self::SsrfBlocked(_) => ErrorCode::SsrfBlocked,
            Self::InvalidUrl(_) | Self::InsecureDowngrade => ErrorCode::InvalidUrl,
            Self::AuthExpired { .. } => ErrorCode::Unauthorized,
            Self::VpnKillSwitchTriggered(_) => ErrorCode::VpnKillSwitchTriggered,
            _ => ErrorCode::InternalError,
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Dns(_) | Self::RateLimited { .. } | Self::Timeout(_) | Self::Transport(_)
        )
    }
}

/// Storage, coalescing buffer, filesystem & integrity errors (`dm-storage`).
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum StorageError {
    #[error("file exceeds FAT32 4 GiB limit ({size} bytes)")]
    Fat32SizeLimit { size: u64 },

    #[error("insufficient disk space: need {needed} bytes, available {available} bytes")]
    InsufficientDiskSpace { needed: u64, available: u64 },

    #[error("destination already exists")]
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
