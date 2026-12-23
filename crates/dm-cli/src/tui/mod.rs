//! `downdeck tui`: terminal UI over the same [`IpcClient`] the rest of the CLI uses - the local IPC
//! daemon, or `--remote https://...` with `--token-env` / `--pin-sha256` (the client is built by
//! `main` and is transport-agnostic).
//!
//! The [`sanitize`] module is always compiled (the thin CLI uses it for `downdeck peers` and other
//! human-readable output); everything else needs feature `tui`.

pub mod sanitize;

#[cfg(feature = "tui")]
pub mod app;
#[cfg(feature = "tui")]
pub mod ui;

#[cfg(feature = "tui")]
mod runtime;

#[cfg(feature = "tui")]
pub use runtime::{TerminalGuard, TuiError, load_snapshot, require_tty, run, user_message};
