#![forbid(unsafe_code)]

//! Versioned zero-I/O wire DTOs, error envelopes, WebSocket event types,
//! and secret redaction primitives for `EASY DOWNLOAD`.

pub mod allowed_hosts;
pub mod base64;
pub mod curl;
pub mod error;
pub mod receipt;
pub mod redacted;
pub mod request_headers;
pub mod v1;

/// Current local and remote IPC API major version (`/v1/...`).
pub const API_VERSION: u32 = 1;

/// Canonical suffix for in-progress partial download files.
pub const PARTIAL_FILE_EXTENSION: &str = "edpart";

pub use error::{ErrorCode, ErrorDetail, ErrorEnvelope};
pub use redacted::Redacted;
