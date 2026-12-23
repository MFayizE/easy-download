# tauri-desktop-shell Specification

## Purpose

Define the Tauri v2 (`>= 2.13.1`) desktop shell as a thin, least-privilege IPC client of `downdeck-daemon`: Rust-only daemon access, tray `window.destroy()` lifecycle, single-instance, remembered geometry, portable mode, strict security hardening, and signed non-downgradable updates, without adding `ring`, `reqwest`, `openssl`, or `native-tls` to the desktop dependency graph.

## Requirements

### Requirement: Rust-Only Thin IPC Client Boundary
The desktop Rust backend SHALL be the only component that talks to `downdeck-daemon`, using `dm-ipc` with the `client` feature. The WebView MUST NOT receive the bearer token, socket or pipe handles, or arbitrary daemon routes, and MUST only call a fixed set of typed Tauri commands. The desktop crate MUST NOT depend on `dm-core`, `dm-db`, `dm-net`, or `dm-storage`.

#### Scenario: Token and transport never reach the WebView
- **WHEN** all Tauri command responses, events, and the built frontend bundle are scanned for the daemon token value, `Authorization`, pipe names, and socket paths
- **THEN** zero matches MUST be found

#### Scenario: Unknown or malformed command input is rejected
- **WHEN** the WebView invokes a command with an unknown field, an oversize URL (`> 8 KiB`), or an id that is not a valid download id
- **THEN** the command MUST fail with a typed validation error and MUST NOT issue any daemon request

#### Scenario: Forbidden crate dependencies are absent
- **WHEN** `cargo tree -p downdeck-desktop` is inspected
- **THEN** it MUST NOT list `dm-core`, `dm-db`, `dm-net`, or `dm-storage`

### Requirement: Daemon Lifecycle Supervision and Adoption
On startup the shell SHALL discover a running daemon via the Phase 1 lockfile and `GET /v1/health`, adopting it when present and spawning the bundled `downdeck-daemon` sidecar only when absent, with bounded backoff and a visible connection state. On quit it MUST NOT stop a daemon that has active downloads unless the user explicitly chooses to.

#### Scenario: Existing daemon is adopted, not duplicated
- **WHEN** a CLI-started `downdeck-daemon` is running and the desktop app launches
- **THEN** the app MUST connect to it and MUST NOT spawn a second daemon process

#### Scenario: Daemon unavailable surfaces a retryable error
- **WHEN** the sidecar fails to start or `/v1/health` is unreachable for `10 s`
- **THEN** the UI MUST show a Disconnected state with a Retry action and MUST NOT display stale progress as live

### Requirement: Tray Minimize Destroys the Window
Minimizing or closing to tray SHALL persist UI state and then call `window.destroy()` so the WebView process is released, and restoring SHALL recreate the window via `WebviewWindowBuilder` with the saved geometry and a full resync. While the window is destroyed the combined desktop-plus-daemon RSS MUST stay below `40 MB`.

#### Scenario: Tray-idle memory budget
- **WHEN** the window is destroyed, no downloads are active, and the process set has settled for `30 s` on Windows, macOS, and Linux
- **THEN** combined RSS of the shell, any WebView helper processes, and `downdeck-daemon` MUST be below `40 MB`, measured and recorded verbatim

#### Scenario: Restore recreates state, not a hidden window
- **WHEN** the user restores from the tray after a destroy
- **THEN** a new window MUST be built at the saved geometry, the table MUST resync from the daemon, and no hidden WebView MUST have existed in between

### Requirement: Single Instance and Remembered Window Geometry
A second launch SHALL forward validated URL arguments to the running instance and restore or create its window. Window geometry and UI state MUST persist across launches and be validated against attached monitors, falling back to a centered default when the saved rectangle is not visible.

#### Scenario: Second launch restores the first instance
- **WHEN** the app is launched again while minimized to tray
- **THEN** no second process MUST remain and the first instance MUST show its window at the saved geometry

#### Scenario: Off-screen geometry is repaired
- **WHEN** the saved window rectangle lies on a monitor that is no longer attached
- **THEN** the window MUST open centered on the primary monitor within its work area

### Requirement: Portable Mode via AppDirectoriesOverride
When portable mode is active the shell SHALL redirect app data, config, and `ui-state.json` to `./data/` using `AppDirectoriesOverride`, matching the daemon. On macOS, where WKWebView ignores arbitrary data directories, the shell MUST document and surface that WebKit cache stays in the OS location (ADR-005).

#### Scenario: Portable run writes only under the data directory
- **WHEN** the app runs in portable mode on Windows or Linux and a filesystem write trace is captured over a full session
- **THEN** all application-owned writes MUST fall under `./data/` or the user-chosen download directories

#### Scenario: macOS caveat is disclosed
- **WHEN** portable mode is active on macOS
- **THEN** Settings and the release notes MUST state that WebKit's own cache is not relocated

### Requirement: Tauri v2 Security Hardening
The shell SHALL use `tauri >= 2.13.1`, ship no `tauri-plugin-http`, grant the WebView no `http`, `fs`, `shell`, `dialog`, `opener`, `notification`, or `updater` permissions (using `opener`, `dialog`, and `notification` only from Rust commands), and set a CSP whose `script-src` excludes `data:`, `blob:`, and `unsafe-eval`. `on_navigation` MUST deny every URL except the app origin, and new-window requests MUST be denied.

#### Scenario: Capability and CSP assertions pass
- **WHEN** CI parses `tauri.conf.json`, `capabilities/*.json`, and `Cargo.lock`
- **THEN** no `http:*`, `fs:*`, `shell:*`, `dialog:*`, `opener:*`, `notification:*`, or `updater:*` permission and no `tauri-plugin-http` crate MUST exist, `package.json` MUST list no `@tauri-apps/plugin-*` package, and the CSP MUST contain no `data:`, `blob:`, or `unsafe-eval` in `script-src`, with `'unsafe-inline'` permitted only in `style-src-attr`

#### Scenario: External navigation is blocked
- **WHEN** the WebView attempts to navigate to, or open a window for, `https://example.com` or any non-app origin
- **THEN** the navigation MUST be denied and the app MUST NOT load the remote page

#### Scenario: Dialog results are not trusted
- **WHEN** a directory is chosen through the native dialog
- **THEN** only a Rust command MUST open the dialog, and the daemon MUST validate the resulting path before it is used

### Requirement: Signed, Non-Downgradable Update Verification
Updates SHALL be verified in Rust: an Ed25519 minisign signature over the update manifest using a compiled-in public key, a strictly monotonic version check against both the running version and a persisted highest-seen version, and artifact hash plus signature checks before any install handoff. The WebView MUST have no updater or downgrade control.

#### Scenario: Downgrade manifest is rejected
- **WHEN** a correctly signed manifest advertises a version lower than the running or highest-seen version
- **THEN** the shell MUST reject it and MUST NOT download or install the artifact

#### Scenario: Unsigned or tampered manifest is rejected
- **WHEN** the manifest signature is missing, invalid, or does not match the manifest bytes
- **THEN** the shell MUST reject the update before any artifact is fetched

#### Scenario: Older signed installer under a forged version is rejected
- **WHEN** a manifest entry's signed artifact hash or signature does not match the downloaded installer
- **THEN** the shell MUST discard the file and MUST NOT launch it

### Requirement: Desktop Dependency Graph Stays Free of Banned Crates
The desktop crate graph SHALL contain zero `ring`, `reqwest`, `openssl`, `openssl-sys`, and `native-tls` crates on all six Tier-1 targets, enforced by its own `deny.toml` with the same bans as the root, and `apps/desktop/src-tauri` MUST be excluded from the root workspace with its own `Cargo.lock`.

#### Scenario: Ban assertions pass on every Tier-1 target
- **WHEN** `cargo deny check` and `cargo tree --target <tier1> -i <crate>` run for each banned crate in `apps/desktop/src-tauri`
- **THEN** each command MUST report zero matches and `cargo deny` MUST exit `0` with no ban exceptions

#### Scenario: Root workspace is unaffected
- **WHEN** the root `Cargo.lock` is inspected after adding the desktop app
- **THEN** it MUST NOT contain `tauri`, `wry`, or `gtk` crates and existing Phase 1 CI jobs MUST remain green

### Requirement: Phase 4 Desktop UI Controls and Rust-Only Clipboard Isolation
`downdeck-desktop` MUST surface Sidecar Manager (with GPL/LGPL disclosure), Post-Processing & Extraction Rules, **Preview in player** (ID-only), opt-in Rust-only Clipboard Monitor (`arboard 3.7.0`), and the session-scoped `60 s` cancelable post-queue Power Countdown while preserving core installers `< 20 MB` and zero `tauri-plugin-clipboard-manager` WebView capabilities.

#### Scenario: Core desktop installer stays under 20 MB without bundled media binaries
- **WHEN** `release.yml` builds installers on all 6 Tier-1 targets
- **THEN** every core desktop installer remains `< 20 MB` (`MIT OR Apache-2.0`) and contains zero bundled `FFmpeg`, `yt-dlp`, or `UnRAR` executables.

#### Scenario: Clipboard access remains strictly unreachable from WebView JavaScript
- **WHEN** `check-tauri-security.mjs` audits `capabilities/` and Rust commands
- **THEN** zero `tauri-plugin-clipboard-manager` permissions or clipboard-read IPC commands are exposed to WebView code.

### Requirement: Phase 5 Multi-Protocol UI Controls with Minimal Drop-Basket Capability
The desktop shell SHALL expose a `NetworkProtocolsTab` (DoH, `bind_interface` by interface name or local IP, `vpn_kill_switch`, the 8 write-only protocol secrets, SFTP TOFU pin form) and `AddUrlDialog` SHALL accept `http(s)`, `sftp`, `ftps`, `ftp`, `s3`, `hf` and `gh` URLs. `apps/desktop/src-tauri/capabilities/drop-basket.json` MUST remain strictly unchanged at 7 minimal permissions, and `downdeck-desktop` MUST retain zero direct protocol/crypto/XML/torrent crate dependencies.

#### Scenario: SFTP host key is pinned only by explicit user action
- **WHEN** the user submits host, port and an OpenSSH public key in the TOFU form
- **THEN** the shell invokes `POST /v1/sftp/approve-host-key`, shows the resulting SHA-256 fingerprint, and a conflicting re-pin is refused with `409`

#### Scenario: Saving settings never resets an offline kill-switch target
- **WHEN** the saved `bind_interface` is not among the currently enumerated adapters or IPs
- **THEN** the dropdown still contains and selects it, labelled `[OFFLINE / NOT FOUND]`

#### Scenario: Drop Basket capability file stays minimal
- **WHEN** `check-tauri-security.mjs` runs in CI
- **THEN** `drop-basket.json` contains exactly the locked 7 minimal permissions with zero Phase 5 additions
