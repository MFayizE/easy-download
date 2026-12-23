//! Wire messages of the `downdeck-plugin-host` stdio protocol v1.
//!
//! Every type uses `deny_unknown_fields`; the enums are externally tagged so a frame carrying two
//! variants (duplicate keys) fails to decode. Error messages are fixed strings
//! ([`ErrorCode::message`]) and never echo guest or request data.

use serde::{Deserialize, Serialize};

/// Protocol version carried in [`Invoke::v`].
pub const PROTOCOL_VERSION: u32 = 1;
/// Default fuel per invocation.
pub const DEFAULT_FUEL: u64 = 50_000_000;
/// Absolute fuel ceiling per invocation.
pub const MAX_FUEL: u64 = 500_000_000;
/// Hard linear-memory ceiling (`32 MiB`).
pub const MAX_MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Hard `.wasm` file cap (`8 MiB`, checked on file length before reading).
pub const MAX_WASM_BYTES: u64 = 8 * 1024 * 1024;
/// Guest output cap (`1 MiB`).
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// Input handed to the guest (`512 KiB`).
pub const MAX_INPUT_BYTES: usize = 512 * 1024;
/// `host_http_get` calls allowed per invocation.
pub const MAX_HTTP_CALLS: u32 = 10;
/// Response bytes the guest may receive from one `host_http_get`.
pub const MAX_HTTP_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
/// Raw bytes per response chunk frame (base64 of this stays far below the 1 MiB frame cap).
pub const HTTP_CHUNK_BYTES: usize = 256 * 1024;
/// URL length cap for `host_http_get`.
pub const MAX_URL_BYTES: usize = 2048;
/// `host_log` message cap.
pub const MAX_LOG_BYTES: usize = 512;
/// `host_log` calls kept per invocation.
pub const MAX_LOGS_PER_CALL: u32 = 32;

/// Plugin hook kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hook {
    /// URL extraction: input is a page/URL context, output lists candidate URLs.
    Extract,
    /// Post-download hook: input is non-secret completed-download metadata.
    PostHook,
}

impl Hook {
    /// Guest export name invoked for this hook.
    #[must_use]
    pub const fn export_name(self) -> &'static str {
        match self {
            Self::Extract => "downdeck_extract",
            Self::PostHook => "downdeck_post_hook",
        }
    }

    /// Wire / manifest spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Extract => "extract",
            Self::PostHook => "post_hook",
        }
    }
}

/// Closed set of failure codes (wire spelling is `snake_case`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    FrameTooLarge,
    ModuleRejected,
    CapabilityDenied,
    CapabilityLimitExceeded,
    FuelExhausted,
    MemoryExceeded,
    DeadlineExceeded,
    Trap,
    OutputTooLarge,
    Internal,
}

impl ErrorCode {
    /// Fixed, data-free message.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid request",
            Self::FrameTooLarge => "frame too large",
            Self::ModuleRejected => "module rejected",
            Self::CapabilityDenied => "capability denied",
            Self::CapabilityLimitExceeded => "capability limit exceeded",
            Self::FuelExhausted => "fuel exhausted",
            Self::MemoryExceeded => "memory limit exceeded",
            Self::DeadlineExceeded => "deadline exceeded",
            Self::Trap => "plugin trapped",
            Self::OutputTooLarge => "output too large",
            Self::Internal => "internal error",
        }
    }
}

/// Daemon → host messages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToHost {
    /// The single invocation request (first frame).
    Invoke(Invoke),
    /// One chunk of a successful `host_http_get` response.
    HttpResponse(HttpChunk),
    /// A failed `host_http_get`.
    HttpFailure(HttpFailure),
}

/// Invocation request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invoke {
    pub v: u32,
    pub hook: Hook,
    /// Hook input (JSON text; opaque to the host).
    pub input: String,
    pub fuel: u64,
    pub max_memory_bytes: u64,
}

/// Response chunk. Chunks arrive in `seq` order starting at `0`; `last` closes the response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpChunk {
    pub status: u16,
    pub seq: u32,
    pub last: bool,
    /// Base64 (standard alphabet) bytes.
    pub data_b64: String,
}

/// `host_http_get` failure. `Fatal` capability violations abort the whole invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpFailure {
    pub code: ErrorCode,
    /// `true` aborts the invocation with `code`; `false` returns `-1` to the guest.
    pub fatal: bool,
}

/// Host → daemon messages.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FromHost {
    /// Capability call mediated by the daemon.
    Call(HostCall),
    /// Final result (exactly one per process).
    Done(Outcome),
}

/// Mediated capability calls (the only things a guest can ask the daemon for).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostCall {
    HttpGet(HttpGetCall),
    Log(LogCall),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpGetCall {
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogCall {
    pub level: u8,
    pub msg: String,
}

/// Final invocation result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub ok: bool,
    /// Guest output (JSON text, `<= 1 MiB`) when `ok`.
    pub output: Option<String>,
    pub error: Option<ErrorCode>,
    pub fuel_used: u64,
}

impl Outcome {
    /// Failure outcome with a closed code.
    #[must_use]
    pub const fn failure(code: ErrorCode, fuel_used: u64) -> Self {
        Self {
            ok: false,
            output: None,
            error: Some(code),
            fuel_used,
        }
    }
}

/// Lowercase hex encoding (digests and key fingerprints).
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 0xf)]])
        .map(char::from)
        .collect()
}
