# media-sidecars-and-preview Specification

## Purpose

Defines the opt-in, SHA-256-pinned external media sidecar manager (`yt-dlp`, `FFmpeg`), discrete `argv` subprocess runner with lossless remux recipes and `< 1 s` process-tree cancellation, bounded HLS/DASH DRM inspection, and ID-only media preview handoff to a user-configured player.

## Requirements

### Requirement: SHA-256 Pinned Optional Sidecar Manager and Anti-`PATH`-Hijack Controls
Optional external media sidecars (`yt-dlp`, `FFmpeg`) MUST remain excluded from core `< 20 MB` `MIT OR Apache-2.0` installers. Managed binaries MUST be SHA-256 pinned in `sidecars.json` and checked for non-symlink and user-owned permissions before every execution.

#### Scenario: Sidecar download verifies official checksum before install
- **WHEN** a user installs `yt-dlp` or `FFmpeg` via the Sidecar Manager
- **THEN** the daemon fetches it through `dm-net` `SecureHttpTransport`, verifies its SHA-256 against the official release checksum file before moving it into `<sidecars_dir>`, writes the pinned digest into `sidecars.json`, and aborts cleanly on mismatch.

#### Scenario: Symlinked or tampered sidecar binary is refused before execution
- **WHEN** a managed binary in `<sidecars_dir>` is replaced by a symlink, has group/world-writable permissions on Unix, or fails its pinned SHA-256 digest
- **THEN** the daemon refuses to execute it and surfaces a tamper/integrity error.

#### Scenario: System `PATH` discovery never executes without explicit user approval
- **WHEN** `yt-dlp`, `FFmpeg`, `7z`, or `unrar` is detected on system `PATH`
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
- **THEN** the Tauri Rust command asks the daemon for the owned `.edpart` path by `id` only and launches `[player_exe, "--", part_path]` via `argv`.
