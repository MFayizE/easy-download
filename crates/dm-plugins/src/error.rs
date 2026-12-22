//! Daemon-side plugin error type. Variants are flat so callers (and tests) match on the exact
//! containment outcome; messages are fixed strings and never echo guest or file data.

use crate::manifest::ManifestError;
use crate::proto::ErrorCode;

/// Everything that can go wrong installing, verifying or invoking a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    // ---- install / registry ----
    Manifest(ManifestError),
    SignatureInvalid,
    UnsignedNotAllowed,
    SignerMismatch,
    Rollback,
    ApprovalMismatch,
    NotFound,
    Disabled,
    HookNotDeclared,
    /// The `.wasm` no longer hashes to the pinned SHA-256 (fail closed, never spawned).
    TamperedWasm,
    /// Not a regular non-symlink owner-only file, or an oversized/unreadable one.
    UnsafeFile,
    Io,
    // ---- invocation (closed host codes) ----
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
    SpawnFailed,
}

impl PluginError {
    /// Stable machine-readable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Manifest(_) => "manifest_invalid",
            Self::SignatureInvalid => "signature_invalid",
            Self::UnsignedNotAllowed => "unsigned_not_allowed",
            Self::SignerMismatch => "signer_mismatch",
            Self::Rollback => "rollback",
            Self::ApprovalMismatch => "approval_mismatch",
            Self::NotFound => "not_found",
            Self::Disabled => "disabled",
            Self::HookNotDeclared => "hook_not_declared",
            Self::TamperedWasm => "tampered_wasm",
            Self::UnsafeFile => "unsafe_file",
            Self::Io => "io",
            Self::InvalidRequest => "invalid_request",
            Self::FrameTooLarge => "frame_too_large",
            Self::ModuleRejected => "module_rejected",
            Self::CapabilityDenied => "capability_denied",
            Self::CapabilityLimitExceeded => "capability_limit_exceeded",
            Self::FuelExhausted => "fuel_exhausted",
            Self::MemoryExceeded => "memory_exceeded",
            Self::DeadlineExceeded => "deadline_exceeded",
            Self::Trap => "trap",
            Self::OutputTooLarge => "output_too_large",
            Self::Internal => "internal",
            Self::SpawnFailed => "spawn_failed",
        }
    }
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Manifest(e) => write!(f, "manifest invalid: {e}"),
            other => f.write_str(match other {
                Self::SignatureInvalid => "plugin signature is invalid",
                Self::UnsignedNotAllowed => "unsigned plugins require explicit --allow-unsigned",
                Self::SignerMismatch => "plugin signer differs from the approved signer",
                Self::Rollback => "plugin version is not newer than the installed version",
                Self::ApprovalMismatch => "approved SHA-256 does not match the plugin package",
                Self::NotFound => "plugin not found",
                Self::Disabled => "plugin is disabled",
                Self::HookNotDeclared => "plugin does not declare this hook",
                Self::TamperedWasm => "plugin module no longer matches its pinned SHA-256",
                Self::UnsafeFile => "plugin file is not a safe owner-only regular file",
                Self::Io => "plugin storage i/o error",
                Self::InvalidRequest => ErrorCode::InvalidRequest.message(),
                Self::FrameTooLarge => ErrorCode::FrameTooLarge.message(),
                Self::ModuleRejected => ErrorCode::ModuleRejected.message(),
                Self::CapabilityDenied => ErrorCode::CapabilityDenied.message(),
                Self::CapabilityLimitExceeded => ErrorCode::CapabilityLimitExceeded.message(),
                Self::FuelExhausted => ErrorCode::FuelExhausted.message(),
                Self::MemoryExceeded => ErrorCode::MemoryExceeded.message(),
                Self::DeadlineExceeded => ErrorCode::DeadlineExceeded.message(),
                Self::Trap => ErrorCode::Trap.message(),
                Self::OutputTooLarge => ErrorCode::OutputTooLarge.message(),
                Self::Internal => ErrorCode::Internal.message(),
                Self::SpawnFailed => "plugin host could not be started",
                Self::Manifest(_) => "",
            }),
        }
    }
}

impl std::error::Error for PluginError {}

impl From<ManifestError> for PluginError {
    fn from(e: ManifestError) -> Self {
        Self::Manifest(e)
    }
}

impl From<ErrorCode> for PluginError {
    fn from(c: ErrorCode) -> Self {
        match c {
            ErrorCode::InvalidRequest => Self::InvalidRequest,
            ErrorCode::FrameTooLarge => Self::FrameTooLarge,
            ErrorCode::ModuleRejected => Self::ModuleRejected,
            ErrorCode::CapabilityDenied => Self::CapabilityDenied,
            ErrorCode::CapabilityLimitExceeded => Self::CapabilityLimitExceeded,
            ErrorCode::FuelExhausted => Self::FuelExhausted,
            ErrorCode::MemoryExceeded => Self::MemoryExceeded,
            ErrorCode::DeadlineExceeded => Self::DeadlineExceeded,
            ErrorCode::Trap => Self::Trap,
            ErrorCode::OutputTooLarge => Self::OutputTooLarge,
            ErrorCode::Internal => Self::Internal,
        }
    }
}
