use dm_protocol::{ErrorCode, ErrorEnvelope};
use thiserror::Error;

/// Typed local IPC server/client error.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("daemon is not reachable at local IPC endpoint: {0}")]
    DaemonUnavailable(String),

    #[error("IPC authentication failed: {0}")]
    Unauthorized(String),

    #[error("API error ({status} {code:?}): {message}")]
    Api {
        status: u16,
        code: ErrorCode,
        message: String,
        retryable: bool,
    },

    #[error("IPC protocol error: {0}")]
    Protocol(String),

    #[error("IPC I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("platform error: {0}")]
    Platform(#[from] dm_platform::PlatformError),
}

impl IpcError {
    pub fn from_api_envelope(status: u16, env: ErrorEnvelope) -> Self {
        if status == 401 {
            return Self::Unauthorized(env.error.message);
        }
        Self::Api {
            status,
            code: env.error.code,
            message: env.error.message,
            retryable: env.error.retryable,
        }
    }
}
