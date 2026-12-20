# post-download-automation Specification

## Purpose

Defines opt-in post-download automation in `dm-postproc`: same-origin sibling checksum verification, local AV CLI verdict fidelity, hash-only VirusTotal v3 lookup (zero file uploads), `argv`-only user hooks, SSRF-safe redacted webhooks, OS-backed `SecretVault` (RAM-only in Portable Mode), and session-scoped cancelable power actions.

## Requirements

### Requirement: Same-Origin Sibling Checksum Auto-Fetch
When explicitly enabled, post-processing MUST probe `.sha256`, `.sha512`, or `SHA256SUMS` strictly on the exact same origin as the completed download with a `<= 64 KiB` response cap and zero cross-origin credential leakage.

#### Scenario: Matching sibling checksum records verified status
- **WHEN** sibling checksum auto-fetch is enabled and the same-origin `.sha256` file matches the downloaded file
- **THEN** the daemon records the verified checksum verdict in SQLite history without re-reading across origins or leaking `Authorization`/`Cookie` headers.

#### Scenario: Oversized or malformed checksum file fails safely
- **WHEN** a sibling checksum endpoint returns more than `64 KiB` or unparseable garbage
- **THEN** the parser aborts safely without panic or OOM and preserves the completed file intact.

### Requirement: Opt-In Local Antivirus CLI Scanning
Local antivirus scanning MUST default strictly **OFF**, invoke configured scanners solely via `argv` (`--`), and report exit codes honestly without ever masking warnings as clean.

#### Scenario: Windows Defender `MpCmdRun.exe` exit code semantics
- **WHEN** Defender scan is enabled and `MpCmdRun.exe -Scan -ScanType 3 -File <path>` exits with `0`
- **THEN** the daemon records `clean`.
- **WHEN** `MpCmdRun.exe` exits with `2`
- **THEN** the daemon records a warning (`threat_or_error_manual_review`) and alerts the user honestly instead of claiming clean.

#### Scenario: ClamAV exit code semantics
- **WHEN** `clamscan --no-summary -- <path>` exits with `0`, `1`, or `2`
- **THEN** the daemon records `clean`, `threat_detected`, or `scan_error` respectively and never deletes the file automatically.

### Requirement: Opt-In Hash-Only VirusTotal v3 Lookup
VirusTotal v3 integration MUST default strictly **OFF**, MUST NEVER upload file bytes, and MUST enforce a `4 req/min` token bucket with the API key stored in `Redacted<String>` (OS keychain in Standard Mode, session RAM in Portable Mode).

#### Scenario: Hash-only lookup queries SHA-256 without uploading file data
- **WHEN** VirusTotal lookup is enabled and an API key is configured
- **THEN** `dm-postproc` sends only `GET https://www.virustotal.com/api/v3/files/{sha256}` with `x-apikey` through `dm-net` `SecureHttpTransport` and stores only the compact summary JSON (never the API key) in SQLite.

#### Scenario: Rate limit backs off cleanly
- **WHEN** VirusTotal returns HTTP `429` or the local `4 req/min` token bucket is empty
- **THEN** the lookup queues/backs off gracefully without blocking downloads or leaking the API key in errors.

### Requirement: `argv`-Only User Hooks, SSRF-Safe Webhooks, and Session-Scoped Power Countdown
User hooks and webhooks MUST execute with zero shell interpolation and zero secret leakage. Post-queue power actions MUST be session-scoped (never persisted across daemon restarts) and gated by a cancelable `60 s` countdown.

#### Scenario: User hook substitutes template tokens as discrete `argv` elements
- **WHEN** a user hook executes with `args_template: ["--file", "{file}", "--sha", "{sha256}"]` on a filename containing shell metacharacters
- **THEN** the OS receives each token as a literal `argv` string with zero shell parsing and enforces a `60 s` timeout.

#### Scenario: Webhook URL blocks SSRF targets by default
- **WHEN** a webhook URL resolves to `127.0.0.1`, `::1`, or RFC1918 private space
- **THEN** `dm-net` `SecureHttpTransport` rejects delivery cleanly and never leaks the webhook URL/token in `tracing` logs.

#### Scenario: Post-queue sleep or shutdown requires a cancelable 60-second countdown
- **WHEN** a session-scoped power action is armed and active/queued downloads reach `0`
- **THEN** Desktop displays a `60 s` cancelable countdown dialog before invoking OS sleep/shutdown, and restarting the daemon clears any armed power action.
