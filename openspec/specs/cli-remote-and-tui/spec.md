# cli-remote-and-tui Specification

## Purpose

Defines `downdeck --remote`, `downdeck remote key|cert`, certificate pinning and `downdeck tui` in the thin `dm-cli` client.

## Requirements

### Requirement: HTTPS-Only Remote CLI with Env-Only Token
`downdeck --remote <URL>` MUST accept only `https://` URLs, read the API key solely from `DOWNDECK_REMOTE_TOKEN` (or the variable named by `--token-env`), expose no `--token` argument, never print the key, and expose no flag that disables certificate verification.

#### Scenario: Plaintext remote refused
- **WHEN** `downdeck --remote http://nas.local:8443 list` is run
- **THEN** it exits non-zero without sending any request

#### Scenario: No skip-verify option
- **WHEN** the CLI help and argument parser are scanned
- **THEN** no insecure, skip-verify or `--token` flag exists

### Requirement: Pinned Certificate Verification with Handshake Signature Check
`--pin-sha256` MUST install a custom `rustls` `ServerCertVerifier` that matches the leaf certificate SHA-256 in constant time, checks the validity window, and delegates TLS 1.2 and 1.3 handshake signature verification to the `aws-lc-rs` provider; without a pin the platform verifier MUST be used.

#### Scenario: Valid pin with wrong signature fails
- **WHEN** a server presents the pinned certificate but cannot sign the handshake with its key
- **THEN** the connection fails

#### Scenario: Wrong pin fails
- **WHEN** the presented leaf hash differs from `--pin-sha256`
- **THEN** the connection fails before any request is sent

#### Scenario: Expired pinned certificate fails
- **WHEN** the pinned certificate is outside its validity window
- **THEN** the connection fails

### Requirement: Remote Key and Certificate Management Commands
`downdeck remote key create|list|revoke` MUST operate only over local IPC and print a created secret exactly once; `downdeck remote cert generate` MUST create a self-signed certificate via `rcgen` with `aws_lc_rs` (no `ring`), write the key with owner-only permissions and print the SHA-256 fingerprint.

#### Scenario: Secret shown once
- **WHEN** a key is created
- **THEN** the secret is printed once and `list` shows only id, label, scope and timestamps

#### Scenario: Generated key permissions
- **WHEN** `downdeck remote cert generate` writes the key file
- **THEN** it is owner-only and the daemon accepts it at startup

### Requirement: TUI with Sanitized Rendering
`downdeck tui` MUST work over local IPC or `--remote`, refuse non-TTY stdout, never execute server-supplied data, and render every server-supplied string through a sanitizer that removes C0/C1/ESC and bidi controls and clamps widths.

#### Scenario: Terminal escape injection neutralized
- **WHEN** a filename contains `\x1b]52;c;...`, CSI sequences or a bidi override
- **THEN** the rendered buffer contains no control characters

#### Scenario: Non-TTY refused
- **WHEN** `downdeck tui` is run with stdout redirected
- **THEN** it exits non-zero with a message

### Requirement: Thin-Client Boundary and Size Budget
`dm-cli` with features `tui` and `remote` MUST NOT depend on `rusqlite`, `axum`, `quinn`, `dm-core`, `dm-db`, `dm-net` or `dm-storage`, MUST add only whitelisted TUI and TLS crates, and `downdeck` MUST stay `<= 8,000,000 B`.

#### Scenario: Boundary gate
- **WHEN** CI inspects `cargo tree -p dm-cli --features tui,remote` on all 6 targets
- **THEN** no forbidden or banned crate appears

#### Scenario: Size gate
- **WHEN** the `remote-ci` job measures `downdeck`
- **THEN** it fails above `8,000,000 B`

### Requirement: Terminal Theme
The terminal interface SHALL take its colours from one theme. When `NO_COLOR` is set to a value that is not empty, it MUST use no colour. States MUST have a text label, and the ASCII logo MUST appear only on the help screen.

#### Scenario: Colour disabled
- **WHEN** `downdeck tui` runs with `NO_COLOR=1`
- **THEN** the rendered buffer contains no foreground or background colour, and every state can still be read

#### Scenario: JSON output stays clean
- **WHEN** a command runs with `--json`
- **THEN** its output contains no logo and no colour sequence
