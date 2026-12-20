//! Pure-Rust SFTP driver (`russh 0.66.2` + `russh-sftp 4.0.0`) with strict
//! app-owned `known_hosts`, explicit TOFU SHA-256 fingerprint pinning, Standard
//! vs Portable `~/.ssh` isolation, SSRF validation, offset resume, and OS MOTW
//! (`ADR-023`, `T26`).

pub mod client;
pub mod known_hosts;

pub use client::{
    ParsedSftpUrl, SftpAuth, SftpClient, SftpDownloadConfig, SftpDownloadReport, SftpError,
    parse_sftp_url,
};
pub use known_hosts::{
    HostKeyCheck, KnownHostsMode, KnownHostsStore, format_host_entry, format_sha256_fingerprint,
    verify_host_key,
};
