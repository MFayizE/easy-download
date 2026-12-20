# Proposal: Phase 4 — Media Streams, Safe Auto-Extraction & Post-Download Automation

## Why

Phases 1–3 delivered the high-speed download engine (`ezdl-daemon` + `ezdl`), the thin Tauri v2 desktop client (`ezdl-desktop`), and the zero-injection MV3 browser bridge (`ezdl-native-host` + `apps/extension` with LinkGrabber v1 & Smart Refresh). Real-world power users now expect four remaining IDM-killer capabilities without compromising our `< 20 MB` `MIT OR Apache-2.0` core installers, zero-telemetry guarantee, or strict security posture:

1. **Safe Auto-Extraction** for `.zip`, `.tar.{gz,zst,bz2,xz}`, `.7z` (and external-only `.rar` sidecar), hardened against zip-slip, symlinks, decompression bombs, and **`CVE-2026-58052`** NTFS ADS MOTW bypass.
2. **Media Stream Capture & Sidecar Bridge** (`yt-dlp` + `FFmpeg` strictly isolated per ADR-006, browser HLS/DASH/progressive sniffer with **zero** new extension permissions and explicit DRM refusal, plus Instant Media Preview wired to Phase 1's `HeadTailPreview`).
3. **Visual LinkGrabber v2 & Opt-In Desktop Clipboard Monitor** (nested packages grouped by domain/type/regex, gallery pagination helper).
4. **Post-Download Automation** (same-origin sibling checksum auto-fetch, opt-in local AV CLI + hash-only VirusTotal v3, `argv`-only user hooks, SSRF-safe webhooks, and session-scoped cancelable power actions).

## What Changes

- **New workspace crate `crates/dm-postproc`** (11th acyclic crate, strictly isolated from `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop`) hosting:
  - Safe archive extraction (`zip 9.10.0` `default-features = false`, `sevenz-rust2 0.28.0`, `tar 0.4.47`, `flate2 1.1.11`, `bzip2 0.6.1`, `ruzstd 0.9.1`, `lzma-rust2 0.26.1` `default-features = false` — **100% pure-Rust default, zero C `-sys` archive builds**, external `.rar` sidecar runner) with unconditional ADS/NTFS-stream rejection and OS MOTW propagation.
  - Managed optional external sidecar manager & `argv`-only subprocess runner (`yt-dlp`, `FFmpeg`, optional `7z`/`unrar`) with SHA-256 verification and GPL/LGPL disclosure.
  - Post-download pipeline: sibling checksum auto-fetch (`<= 64 KiB`), local AV (`MpCmdRun.exe` / `clamscan`), hash-only VirusTotal v3 (`Redacted<String>` key), `argv`-only hooks, SSRF-safe webhooks, and power-action trigger.
  - Secret vault abstraction (`keyring-core` + native OS stores; explicit fail-closed portable policy).
- **Additive `/v1/...` IPC endpoints** in `dm-protocol` / `dm-ipc` / `dm-daemon` for extraction jobs, sidecar status/install/media enqueue, instant media preview launch, post-processing rules, and automation events.
- **Desktop UI (`apps/desktop`)**: Sidecar Manager (with GPL/LGPL consent), Post-Processing & Extraction Rules tab, **Preview in player** button on `MediaPreviewReady` downloads, opt-in **Clipboard Monitor** (OFF by default), and `60 s` cancelable post-queue Sleep/Shutdown countdown dialog.
- **Browser Extension (`apps/extension`)**: Tab-scoped HLS/DASH/progressive stream sniffer using existing optional `webRequest` (zero new permissions, zero `content_scripts`, DRM labelled unsupported) + LinkGrabber v2 collapsible Nested Packages.

## Non-Goals (Unchanged)

- **Zero DRM circumvention** (Widevine, PlayReady, FairPlay streams are detected and clearly labelled unsupported).
- **Zero bundling** of GPL/LGPL/non-free binaries (`FFmpeg`, `yt-dlp`, `UnRAR`) inside core `< 20 MB` installers.
- **Zero file uploads** to VirusTotal or any third-party service (SHA-256 hash lookup only, strictly opt-in).
- **Zero shell interpolation** (`sh -c` / `cmd.exe /C`) for sidecars, AV scanners, players, or user hooks.

## Impact

- **Core installers:** Remain `< 20 MB` (`MIT OR Apache-2.0`); archive crates add minimal binary footprint (no C crypto/TLS; zero `ring`/`reqwest`).
- **Workspace graph:** `10 -> 11` acyclic crates (`dm-cli`, `dm-native-host`, `ezdl-desktop` remain thin clients).
- **Security:** Adds threats `T15–T22` and 3 new `cargo-fuzz` targets (`fuzz_archive_member_paths`, `fuzz_hls_dash_manifest`, `fuzz_checksum_file`).
- **Documentation:** Research ledger in `docs/architecture/10_PHASE_4_MEDIA_AND_AUTOMATION_RESEARCH.md` + draft ADRs `ADR-017..ADR-021`.
