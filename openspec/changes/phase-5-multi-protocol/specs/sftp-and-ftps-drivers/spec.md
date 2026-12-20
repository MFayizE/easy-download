# sftp-and-ftps-drivers Specification

## Purpose

Defines pure-Rust SFTP (`russh` + `russh-sftp`) and FTPS (`suppaftp`) protocol drivers with strict host-key verification, app-owned `known_hosts` isolation, TLS-by-default FTPS, CRLF defense-in-depth, and `SecretVault` credential hygiene.

## ADDED Requirements

### Requirement: Pure-Rust SFTP Driver with Strict `known_hosts` and App-Owned TOFU Pins
The `dm-protocols::sftp` module MUST use `russh 0.66.2` (`aws-lc-rs`, `ssh-ed25519`, `chacha20-poly1305`, zero `ring`/`3des`/`dsa`) and `russh-sftp 4.0.0`, forbidding blind accept-all host keys. Standard Mode MUST read `~/.ssh/known_hosts` read-only and write TOFU pins atomically (`0600` Unix) to `<app_data>/config/known_hosts`; Portable Mode MUST use only `<portable_root>/data/config/known_hosts`.

#### Scenario: Unknown SSH host key pauses for explicit TOFU fingerprint approval
- **WHEN** connecting to an SFTP server whose host key is absent from `known_hosts`
- **THEN** the connection fails closed before sending credentials and returns the SHA-256 host-key fingerprint for explicit user confirmation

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
