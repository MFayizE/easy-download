# media-sidecars-and-preview Specification

## Purpose

Defines the opt-in, SHA-256-pinned external media sidecar manager (`yt-dlp`, `FFmpeg`), discrete `argv` subprocess runner with lossless remux recipes and `< 1 s` process-tree cancellation, bounded HLS/DASH DRM inspection, and ID-only media preview handoff to a user-configured player.

## Requirements

### Requirement: SHA-256 Pinned Optional Sidecar Manager and Anti-`PATH`-Hijack Controls
Optional external sidecars (`yt-dlp`, `FFmpeg`, Deno) MUST remain excluded from core `< 20 MB` `MIT OR Apache-2.0` installers. Managed binaries MUST be SHA-256 pinned in `sidecars.json` and checked for non-symlink and user-owned permissions before every execution.

#### Scenario: Sidecar download verifies official checksum before install
- **WHEN** a user installs `yt-dlp` or `FFmpeg` via the Sidecar Manager
- **THEN** the daemon fetches it through `dm-net` `SecureHttpTransport`, verifies its SHA-256 against the official release checksum file before moving it into `<sidecars_dir>`, writes the pinned digest into `sidecars.json`, and aborts cleanly on mismatch.

#### Scenario: Symlinked or tampered sidecar binary is refused before execution
- **WHEN** a managed binary in `<sidecars_dir>` is replaced by a symlink, has group/world-writable permissions on Unix, or fails its pinned SHA-256 digest
- **THEN** the daemon refuses to execute it and surfaces a tamper/integrity error.

#### Scenario: System `PATH` discovery never executes without explicit user approval
- **WHEN** `yt-dlp`, `FFmpeg`, `7z`, `unrar`, `deno`, or `node` is detected on system `PATH`
- **THEN** it is shown solely as a suggestion until the user explicitly approves that exact canonical absolute path in Settings; download folders are NEVER auto-scanned for executables.

### Requirement: LGPL-Default `FFmpeg` Variant with Optional Explicit GPLv3 Consent
The Sidecar Manager MUST default `FFmpeg` installs to an **LGPL** build (supporting lossless `-c copy` remuxing, `-movflags +faststart`, chapters, subtitles, and cover thumbnails) and gate any **GPL** build behind explicit user consent (`OD-4.4`).

#### Scenario: GPL build requires explicit license disclosure acceptance
- **WHEN** a client calls `POST /v1/sidecars/ffmpeg/install` with `variant: "gpl"` and `license_accepted: false`
- **THEN** the daemon rejects the request with `400`/`409` without downloading any binary.

### Requirement: Hardened `argv`-Only Media Subprocess Runner
All `yt-dlp` and `FFmpeg` invocations MUST execute strictly via `Command::new(exe).args(&argv)` with zero shell invocation, bounded progress line parsing (`<= 16 KiB/line`), and `< 1 s` process-tree cancellation.

#### Scenario: Metacharacter filenames and URLs cannot inject shell commands
- **WHEN** a media title or URL contains `$(id)`, `; echo pwned`, or `& calc`
- **THEN** `yt-dlp` receives `--no-config`, `--no-exec`, `--no-playlist` (unless opted in), `--newline`, `--progress`, `--`, and discrete `argv` elements with zero shell expansion.

#### Scenario: SponsorBlock defaults strictly off
- **WHEN** the user has not explicitly enabled SponsorBlock
- **THEN** `--sponsorblock-remove` is omitted from `yt-dlp` arguments.

#### Scenario: Cancellation terminates the full process tree within 1 second
- **WHEN** a user cancels an active `yt-dlp` or `FFmpeg` job
- **THEN** the entire process tree (Windows Job Object / Unix process group) terminates in `< 1 s`.

### Requirement: ID-Only, Media-Only Instant Media Preview
Desktop Instant Media Preview MUST accept only a validated `download_id` from WebView code, verify the target is a media download, and launch only the Settings-configured player binary via `argv`.

#### Scenario: Non-media downloads are refused for preview
- **WHEN** a user or WebView invokes `preview_media { id }` on an executable, script, or archive download
- **THEN** the daemon refuses the preview request and launches no external process.

#### Scenario: Media preview launches configured player via `argv` without JS path input
- **WHEN** a `HeadTailPreview` video/audio download emits `MediaPreviewReady` and the user clicks **Preview in player**
- **THEN** the Tauri Rust command asks the daemon for the owned `.ddpart` path by `id` only and launches `[player_exe, "--", part_path]` via `argv`.

### Requirement: Managed Deno Installation
The Sidecar Manager SHALL offer Deno for all six supported targets. It MUST check the downloaded archive against both the release checksum file and the digest published by GitHub, and MUST refuse the install if either is missing or different. It MUST extract only the one expected program file, with a size limit of `160 MiB` that does not rely on the size the archive declares, and MUST pin the SHA-256 of the extracted file.

#### Scenario: Checksum formats
- **WHEN** Deno is installed on Windows, where the checksum file is `Get-FileHash` text with uppercase hex and CRLF line ends, or on Linux or macOS, where it is the standard format
- **THEN** the checksum is read correctly on each system

#### Scenario: Hash sources disagree
- **WHEN** the archive matches the checksum file but not the GitHub digest, or the reverse
- **THEN** the install is aborted and no file remains

#### Scenario: Hostile archive
- **WHEN** the archive contains an additional file, a link, a path with `..`, a duplicate of the expected name, or a program larger than the limit
- **THEN** the install is refused and nothing is written outside the staging folder

### Requirement: Explicit JavaScript Runtime for `yt-dlp`
Every `yt-dlp` start MUST pass `--no-js-runtimes` and `--no-remote-components`. When a verified runtime exists, it MUST also pass `--js-runtimes` with the runtime name and its absolute path. The runtime MUST be verified immediately before each start. `yt-dlp` MUST NOT be left to search for a runtime.

#### Scenario: Planted runtime ignored
- **WHEN** a `deno.exe` exists in the download folder, the working directory or `PATH` but is not approved
- **THEN** it is never started

#### Scenario: Private temporary folder
- **WHEN** `yt-dlp` starts
- **THEN** its temporary files go to a new folder under the data directory that only the user can open, and the folder is removed after success, failure or cancellation

#### Scenario: Runtime changed after installation
- **WHEN** the runtime file no longer matches its pinned hash
- **THEN** neither it nor `yt-dlp` is started, and an integrity error is shown

#### Scenario: No runtime
- **WHEN** no runtime is installed or approved
- **THEN** `yt-dlp` runs without one, and a site that needs a runtime reports how to add it

### Requirement: User-Supplied JavaScript Runtime
A user SHALL be able to approve the exact path of an existing Deno `>= 2.8.1` or Node `>= 22` instead of installing Deno. Node MUST NOT be offered as a managed install. An approved path MUST follow the same ownership, link and hash checks as other approved sidecars. When both exist, Deno SHALL be used.

#### Scenario: Existing Node approved
- **WHEN** the user approves an absolute path to Node `22` or later
- **THEN** `yt-dlp` receives `--js-runtimes node:<that path>`

#### Scenario: Version too old
- **WHEN** the approved program reports Deno `2.8.0` or Node `20`
- **THEN** approval is refused with the required version

#### Scenario: Program updated by the system
- **WHEN** a package manager replaces an approved program
- **THEN** it is not started until the user approves the new version

### Requirement: Sidecar Updates With Minimum Versions and Rollback
Checking for an update and installing one MUST be separate user actions, and both MUST be local-only. `yt-dlp` below `2026.07.04` and managed Deno below `2.8.1` MUST NOT be started. An update SHALL keep the previous version for one rollback. A rollback MUST be verified again and MUST be refused below the minimum version.

#### Scenario: Update without risk to the working version
- **WHEN** an update fails its hash check or is interrupted
- **THEN** the installed version remains in place and usable

#### Scenario: Version below the minimum
- **WHEN** the installed `yt-dlp` is older than `2026.07.04`
- **THEN** the job does not start, and the user is offered an update

#### Scenario: Rollback
- **WHEN** the user rolls back after an update
- **THEN** the previous version is verified and used, unless it is below the minimum version

#### Scenario: Never updated silently
- **WHEN** a newer version is available
- **THEN** nothing is downloaded or installed until the user asks

### Requirement: Informed First Use
Before the first install, the application SHALL show each program's name, publisher, license, download size and purpose. Nothing MUST be downloaded until the user accepts.

#### Scenario: Prompt declined
- **WHEN** the user declines
- **THEN** nothing is downloaded, and streams supported by the native engine still work
