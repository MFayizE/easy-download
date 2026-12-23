# Proposal: Phase 7 — Native Media Engine & v1.1 Category-Killer Pack

> **Status:** LOCKED at Gate 2 (2026-12-22). Gate 1 is approved, with rulings on `OD-7.1`–`OD-7.6` and refinements `RF-1`–`RF-4` in `design.md` §3 and §10. No code, `Cargo.toml` or CI change has been made. Evidence: `docs/architecture/12_PHASE_7_NATIVE_MEDIA_AND_UX_RESEARCH.md`.

## Why

Saving a video from an ordinary HLS or DASH site currently requires the user to install `yt-dlp` and FFmpeg first. Most competing tools have the same first-use problem. YouTube has also become harder: current `yt-dlp` needs an external JavaScript runtime, which users must find and configure themselves.

Phase 7 removes both obstacles, and adds the power-user, remote and AI-assistant features that follow naturally from the Phase 6 remote daemon.

Measurements that shaped this proposal:

- `shiguredo_mp4` adds one crate and, with TS handling, about 178 KB. Output from two public reference streams played correctly in Chrome.
- A 112-byte hostile segment made that crate allocate 1.49 GB, so a guard in front of it is mandatory.
- The `arm64` image has 1.27 MB left under its 60 MB gate. A different base image raises that to 13.07 MB.

## What Changes

- **`M7.1` Native media engine.** `dm-protocols::stream` plans HLS and DASH downloads, fetches segments in parallel through `dm-net`, decrypts clear-key AES-128, and writes a faststart `.mp4` using `shiguredo_mp4`. On-demand streams only. The finished file carries the OS download mark. New fuzz targets: `fuzz_hls_segment_plan`, `fuzz_mp4_fmp4_demux`.
- **`M7.2` Sites that need `yt-dlp`, and the extension.** `SidecarKind::Deno` with verified `.zip` installation; explicit `--js-runtimes` path; one-click update with a minimum version and rollback; a first-use prompt. The extension gains a stream-count badge, an `Alt+Shift+V` shortcut and a paired video/audio quality picker.
- **`M7.3` Power-user features.** Paste a `curl` command (`parse_curl_command`, `fuzz_curl_parser`); five recent folders and custom headers in the add dialog; a "Why is this slow?" explanation; automatic pause and resume on metered networks.
- **`M7.4` Remote and AI.** `--base-path`; an installable Web UI that password managers can fill; one-click hand-off to a remote NAS; `ezdl mcp`, a scoped stdio server.
- **`M7.5` Trust and distribution.** `.minisig` verification against user-approved keys; signed `.ezdl-receipt.json` export; a free-space check before extraction; an `overflow_dir`; generated Winget, Scoop, Homebrew and AUR files.
- **`M7.6` Exit.** Full end-to-end, security and size verification, a benchmark baseline, and `openspec-verify-change`.

No existing `/v1` route changes its meaning or its access class. All 14 new routes are additive.

## Capabilities

### New Capabilities

- `native-stream-engine`: HLS/DASH planning, parallel segments, clear-key AES-128, TS/fMP4 remuxing, limits and the DRM boundary.
- `curl-command-import`: safe parsing of pasted `curl` commands.
- `download-diagnostics`: evidence-based explanation of slow downloads.
- `metered-network-policy`: detection, automatic pause and automatic resume.
- `remote-handoff`: saved remote daemons and job hand-off.
- `mcp-server`: `ezdl mcp`, its tools, scopes and limits.
- `signature-and-provenance`: minisign verification and signed receipts.
- `package-manager-manifests`: generated and validated release manifests.

### Modified Capabilities

- `media-sidecars-and-preview`: Deno, user-approved runtimes, archive installation, update check, minimum versions, rollback.
- `stream-sniffer-and-linkgrabber-v2`: badge, shortcut and quality picker.
- `native-messaging-host`: messages for stream qualities and stream jobs.
- `high-density-download-ui`: recent folders, custom headers, diagnostics, metered status.
- `daemon-ipc-and-cli`: new routes and commands.
- `remote-daemon-and-auth`: `--base-path`, cookie suffix, remote stream rules and policy rows for the new routes.
- `remote-web-ui`: relative URLs, web manifest, one added CSP directive, login autofill.
- `safe-archive-extraction`: free-space check.
- `routing-scheduling-and-throttling`: `overflow_dir`.
- `container-and-systemd-packaging`: new base image, size budget, `noexec` `/tmp` behaviour.
- `workspace-and-ci`: 371-crate baseline, 20 fuzz targets, new boundary checks, Phase 7 installer growth limit.

## Impact

- **Dependencies:** one new crate in the default daemon, `shiguredo_mp4 =2026.5.0`. The exact CI baseline moves from 370 to 371 crates. The macOS daemon also gains `block2`, `objc2` and `objc2-encode` (`OD-7.3`).
- **Preserved invariants:** zero banned crates on all 6 targets; single `h3 v0.0.9`; zero-ignore `cargo audit` and `cargo deny`; `forbid(unsafe_code)` where it applies today, with new `unsafe` only in `dm-platform`; extension rules `R-1`–`R-14`; web rules `W-1`–`W-9`; installers `< 20 MB`; image `<= 60,000,000 B`.
- **Affected ADRs:** ADR-001–009 stay as they are. ADR-029 gains one CSP directive, and ADR-031 changes base image. ADR-034–039 are accepted.
- **SLO exception (approved):** the 50 ms completion target does not apply to stream jobs, which must assemble at `>= 150 MB/s` instead.
- **Installer growth:** the previous limit of 0.05 MB per phase becomes 1,000,000 B for Phase 7 only.

## Non-goals

- Circumventing DRM in any form: no Widevine, PlayReady, FairPlay, `SAMPLE-AES` or CENC decryption.
- Live streams, transcoding, burned-in subtitles, and streams that change codec part-way.
- Bundling `yt-dlp`, Deno or FFmpeg, or updating them without the user's action.
- A service worker or offline Web UI.
- MCP over HTTP, and MCP tools that delete files, change settings or reach secrets.
- Publishing to any package manager, or tagging a release.
- Code signing and notarization.
