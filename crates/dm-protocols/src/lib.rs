#![forbid(unsafe_code)]

//! Multi-protocol download drivers for `Downdeck` (`Phase 5`).
//!
//! Milestone 5.1 provides bounded, XXE-safe Metalink v4 (RFC 5854) and v3 XML
//! parsing plus concurrent multi-mirror swarming over `dm-net`.

pub mod cloud;
pub mod ftps;
pub mod hooks;
pub mod metalink;
pub mod sftp;
pub mod stream;
pub mod torrent;
