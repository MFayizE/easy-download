//! Sandboxed WASM plugin SDK for Downdeck (Phase 6, Milestone 6.6).
//!
//! Two halves, split by the `supervisor` cargo feature:
//! - **host half** (always compiled; the only thing `downdeck-plugin-host` links): [`frame`],
//!   [`proto`], [`manifest`], [`sandbox`] — `wasmi`, `serde`, `serde_json`, `sha2`, `base64`.
//! - **daemon half** (`supervisor`): `signing`, `registry`, `supervisor` — Ed25519 (`aws-lc-rs`),
//!   the approval registry and the process supervisor (`dm-net`, `dm-platform`).
//!
//! The crate is never linked into `dm-core`, `dm-cli`, `dm-native-host`, the desktop app or the
//! default `downdeck-daemon`; only `dm-daemon --features plugins` enables `supervisor`.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod frame;
pub mod manifest;
pub mod proto;
pub mod sandbox;

#[cfg(feature = "supervisor")]
pub mod error;
#[cfg(feature = "supervisor")]
pub mod registry;
#[cfg(feature = "supervisor")]
pub mod signing;
#[cfg(feature = "supervisor")]
pub mod supervisor;
