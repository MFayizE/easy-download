use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Stable machine-actionable error codes returned across `/v1/...` IPC
/// responses and WebSocket error frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    Unauthorized,
    InvalidUrl,
    SsrfBlocked,
    Fat32SizeLimit,
    InsufficientDiskSpace,
    RemoteFileChanged,
    RefreshIdentityMismatch,
    LocalFileCorrupted,
    NotFound,
    Conflict,
    PayloadTooLarge,
    VpnKillSwitchTriggered,
    InternalError,
}

/// Structured error body nested inside [`ErrorEnvelope`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

/// Standard JSON error envelope returned by all non-2xx `/v1/...` endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorEnvelope {
    pub error: ErrorDetail,
}

impl ErrorEnvelope {
    pub fn new(code: ErrorCode, message: impl Into<String>, retryable: bool) -> Self {
        Self {
            error: ErrorDetail {
                code,
                message: message.into(),
                retryable,
                details: None,
            },
        }
    }

    #[must_use]
    pub fn with_details(mut self, details: Value) -> Self {
        self.error.details = Some(details);
        self
    }
}
