//! `dm-native-host` — Native Messaging host library for the Downdeck browser extension.
//!
//! Milestone 3.1 delivers the boundary-clean skeleton: strict framing ([`frame`]), the closed typed
//! protocol ([`protocol`]), pure sanitization ([`sanitize`]), caller verification ([`caller`],
//! [`ids`]) and a stub session loop ([`serve`]). Daemon IPC (`session.rs`) arrives in M3.2.
//!
//! Boundary: depends only on `dm-protocol`, `dm-ipc` (`client`), `dm-platform`, `serde`,
//! `serde_json`, `tokio`, `url`, `thiserror`. **Nothing here may write to stdout except framed
//! messages** (`clippy::print_stdout` is denied crate-wide).

#![deny(clippy::print_stdout)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod browsers;
pub mod caller;
pub mod frame;
pub mod ids;
pub mod protocol;
pub mod register;
pub mod sanitize;
pub mod serve;
pub mod session;

/// Local daemon IPC client type (used from M3.2; re-exported now to pin the dependency boundary).
pub type DaemonClient = dm_ipc::IpcClient;

/// Standard or portable mode of this host process, resolved exactly like the daemon and CLI
/// (`.portable` next to the executable, `--portable`/`DOWNDECK_PORTABLE` do not apply: Native Messaging
/// cannot pass arguments).
#[must_use]
pub fn host_is_portable() -> bool {
    let exe = std::env::current_exe().ok();
    dm_platform::resolve_app_dirs(None, exe.as_deref()).is_ok_and(|dirs| dirs.is_portable())
}
