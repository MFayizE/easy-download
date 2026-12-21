# sftp-and-ftps-drivers Specification

## Purpose

Defines pure-Rust SFTP (`russh` + `russh-sftp`) and FTPS (`suppaftp`) protocol drivers with strict host-key verification, app-owned `known_hosts` isolation, TLS-by-default FTPS, CRLF defense-in-depth, and `SecretVault` credential hygiene.

## ADDED Requirements

### Requirement: Pure-Rust SFTP Driver with Strict `known_hosts` and App-Owned TOFU Pins
The `dm-protocols::sftp` module MUST use `russh 0.66.2` (`aws-lc-rs`, `ssh-ed25519`, `chacha20-poly1305`, zero `ring`/`3des`/`dsa`) and `russh-sftp 4.0.0`, forbidding blind accept-all host keys. Standard Mode MUST read `~/.ssh/known_hosts` read-only and write TOFU pins atomically (`0600` Unix) to `<app_data>/config/known_hosts`; Portable Mode MUST use only `<portable_root>/data/config/known_hosts`.

#### Scenario: Unknown SSH host key fails closed until explicitly pinned
- **WHEN** connecting to an SFTP server whose host key is absent from `known_hosts`
- **THEN** the connection fails closed before sending credentials and the failure message carries the SHA-256 host-key fingerprint; the transfer succeeds only after the user pins the key via `POST /v1/sftp/approve-host-key` and re-adds it

#### Scenario: Changed SSH host key fails hard with MITM error
- **WHEN** an SFTP server presents a host key that differs from the pinned entry in `known_hosts`
- **THEN** the driver aborts immediately with a host-key mismatch error and refuses to transmit credentials or overwrite the pin

#### Scenario: Portable Mode never reads host `~/.ssh/known_hosts`
- **WHEN** SFTP runs in Portable Mode
- **THEN** only `<portable_root>/data/config/known_hosts` is consulted and written

### Requirement: FTPS Explicit-TLS Default and CRLF Defense-in-Depth
The `dm-protocols::ftps` module MUST use `suppaftp 13.1.0` (`default-features = false, features = ["tokio-rustls-aws-lc-rs"]`), requiring implicit TLS (`ftps://`) or explicit `AUTH TLS` (`PBSZ 0` + `PROT P`) by default. Plaintext `ftp://` MUST be refused unless `allow_plaintext_ftp: true` is explicitly set per download. All FTP command inputs MUST reject `\r`, `\n`, and `\0`.

#### Scenario: Plaintext FTP refused by default
- **WHEN** a user enqueues an `ftp://` URL without `allow_plaintext_ftp: true` on a server that does not support `AUTH TLS`
- **THEN** the transfer fails closed without sending credentials in cleartext

#### Scenario: CRLF injection rejected before issuing FTP command
- **WHEN** an FTP username, password, or remote path contains `\r`, `\n`, or `\0`
- **THEN** the wrapper rejects the request before writing to the control socket

### Requirement: Direct Transfer URLs Validated Before Persistence
`sftp://`, `ftps://` and `ftp://` URLs MUST be parsed and validated synchronously BEFORE any SQLite insert: control characters, empty or directory paths, traversal/unsafe file names and embedded passwords MUST be rejected with `400`. Only the credential-free origin (`sanitized_origin_uri()`, no username/password/query) and the validated file name are persisted. Dials MUST try every SSRF-validated address in order.

#### Scenario: Embedded password never reaches SQLite
- **WHEN** a client enqueues `sftp://user:SUPERSECRET@example.com/file.bin` (or the `ftp://`/`ftps://` equivalent)
- **THEN** the daemon answers `400 InvalidUrl` without echoing the secret, creates no row, and `SUPERSECRET` is absent from the DB, WAL and SHM files

#### Scenario: Dual-stack fallback
- **WHEN** the first validated address of a dual-stack host is unreachable
- **THEN** the SFTP/FTPS control connection falls back to the next validated address
