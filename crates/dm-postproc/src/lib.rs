#![forbid(unsafe_code)]

//! Post-download processing crate for `EASY DOWNLOAD`.
//!
//! Milestone 4.1 provides the audited, 100% pure-Rust safe archive extraction
//! engine ([`archive`]) hardened against zip-slip, symlink/hardlink escapes,
//! decompression bombs, and **`CVE-2026-58052`** NTFS ADS MOTW bypasses.

pub mod archive;
pub mod av;
pub mod checksum;
pub mod hooks;
pub mod media;
pub mod minisign;
pub mod postproc;
pub mod receipt;
pub mod sidecars;
pub mod vault;
pub mod virustotal;
pub mod webhooks;
