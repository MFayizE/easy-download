# Tasks: Phase 4 — Media Streams, Safe Auto-Extraction & Post-Download Automation

> **Gate 2 Status:** Locked (`ADR-017`–`ADR-021`, `OD-4.1`–`OD-4.6`). **Do NOT start `M4.1` until Architect approves Gate 2.**

## M4.1 — `dm-postproc` Scaffold, Pure-Rust Safe Extractor & `CVE-2026-58052` Hardening

- [x] `1.1` Create 11th acyclic workspace crate `crates/dm-postproc` (`unsafe_code = "deny"`, `unwrap_used = "deny"`, `MIT OR Apache-2.0`) with locked pure-Rust archive deps (`zip 9.10.0` `default-features = false`, `sevenz-rust2 0.28.0`, `tar 0.4.47`, `flate2 1.1.11`, `bzip2 0.6.1`, `ruzstd 0.9.1`, `lzma-rust2 0.26.1` `default-features = false`).
- [x] `1.2` Update `ci.yml` (`boundary-audit`, `native-host-boundary`, `desktop-supply-chain`) to enforce zero `dm-postproc`/archive/keyring/C-TLS leaks into `dm-core`, `dm-cli`, `dm-native-host`, and `ezdl-desktop` across all 6 Tier-1 targets; confirm `cargo deny check` and zero-`ring` across all 6 targets.
- [x] `1.3` Implement audited custom per-entry extractor in `crates/dm-postproc/src/archive.rs` (`.zip`, `.tar.{gz,bz2,zst,xz}`, `.7z`, multi-volume `.7z.001` wait, same-volume staging dir, single-folder unwrap, verified-only source cleanup, bomb limits `10×`/`20 GiB`, `50,000` files, `100:1` actual ratio).
- [x] `1.4` Implement fail-closed entry validator (`..`, absolute/drive/UNC, reserved Windows names, symlinks/hardlinks/FIFOs/devices, `mode & 0o0777`, **`CVE-2026-58052`** `:`/ADS rejection) and unconditional parent-to-child OS MOTW propagation via `dm-platform::motw`.
- [x] `1.5` Add unit/integration tests for all archive formats, zip-slip, symlink rejection, decompression bombs (`< 2 s` abort), ADS bypass attempts, MOTW propagation, and add `fuzz/fuzz_targets/fuzz_archive_member_paths.rs` (compiling in `fuzz-compile`).

## M4.2 — Secret Vault, External `.rar`, Media Sidecar Manager & `fuzz_hls_dash_manifest`

- [x] `2.1` Implement `SecretVault` in `crates/dm-postproc/src/vault.rs` using `keyring-core 1.1.0` + native OS stores (`windows-native-keyring-store 1.1.0`, `apple-native-keyring-store 1.0.3`, `zbus-secret-service-keyring-store 1.0.1` `rt-tokio-crypto-rust` — checking Linux `zbus 6` / `secret-service 6.0.0` vs approved Phase 2 `RUSTSEC-2026-0370/0371/0372` notices) and **fail-closed in-memory session-only Portable Mode** (`OD-4.3`).
- [x] `2.2` Implement external `.rar` / `.part1.rar` sidecar bridge (`argv`-only `-y`, `-o<staging>`, `--`, zero bundled UnRAR) running identical post-extraction ADS/symlink/MOTW audit over staging.
- [x] `2.3` Implement `dm-postproc::sidecars` (`yt-dlp`, `FFmpeg` LGPL-default / GPL-opt-in with explicit license consent, `sidecars.json` SHA-256 pinning, non-symlink + `0700` check before every run, suggestion-only `PATH` requiring explicit canonical path approval).
- [x] `2.4` Implement `argv`-only media subprocess runner (`--no-config`, `--no-exec`, `--no-playlist` default, SponsorBlock OFF default, lossless `-c copy` + `-movflags +faststart` + chapters/subs/thumb recipes, `<= 16 KiB/line` parser, `< 1 s` process-tree cancel via Windows Job Object / Unix PGID).
- [x] `2.5` Implement linear bounded (`<= 2 MiB`) HLS/DASH manifest parser & DRM classifier (FairPlay / Widevine / PlayReady) in `dm-postproc::media::manifest` + `fuzz/fuzz_targets/fuzz_hls_dash_manifest.rs`.

## M4.3 — Post-Download Automation, `fuzz_checksum_file` & Additive `/v1` IPC

- [x] `3.1` Implement `PostProcessor` pipeline in `crates/dm-postproc/src/postproc.rs`: same-origin sibling checksum auto-fetch (`<= 64 KiB`, zero cross-origin auth leakage) + `fuzz/fuzz_checksum_file.rs`.
- [x] `3.2` Implement opt-in local AV scanning (`MpCmdRun.exe -Scan -ScanType 3 -File <path>` treating exit `0` clean / exit `2` honest warning; `clamscan --no-summary -- <path>` exit `0`/`1`/`2`) and opt-in hash-only VirusTotal v3 (`GET /api/v3/files/{sha256}`, `4 req/min` bucket, `Redacted<String>` key, zero uploads).
- [x] `3.3` Implement `argv`-only user hooks (`{file}`, `{dir}`, `{filename}`, `{sha256}`, `60 s` timeout), SSRF-safe webhooks (`Redacted<String>` secrets via `dm-net`), and session-scoped power-action state (never persisted across restarts).
- [x] `3.4` Wire additive `/v1` IPC routes (`/v1/sidecars*`, `/v1/media/inspect`, `/v1/media/enqueue`, `/v1/downloads/{id}/extract`, `/v1/downloads/{id}/preview` [ID-only, media-only], `/v1/postproc/settings`, write-only `/v1/vault/{kind}`), SQLite columns (`postproc_status`, `av_verdict`, `vt_summary_json`, `extracted_to`), and `ezdl-native-host` `inspect_stream` + `source: "stream_sniffer"` with negative security tests.

## M4.4 — Extension Stream Sniffer, LinkGrabber v2 & Desktop Automation UI

- [x] `4.1` Add network-free tab-scoped stream sniffer in `apps/extension` (zero new perms, `connect-src 'none'` intact, `<= 20`/tab & `<= 100` global LRU in `storage.session`, `inspect_stream` RPC, **`DRM — Unsupported`** badge with zero download CTA); keep `R-1..R-14` & `98/98` token parity green.
- [x] `4.2` Upgrade LinkGrabber v2 (`apps/extension/entrypoints/linkgrabber/App.svelte`) with collapsible Nested Packages (domain / preset / custom regex group) and user-driven gallery pagination helper (zero background scraping).
- [x] `4.3` Add Desktop UI (`apps/desktop`): Sidecar Manager (GPL/LGPL consent + explicit `PATH` approval), Post-Processing & Extraction Rules tab, **Preview in player** (ID-only Tauri command launching configured player via `argv`), and `60 s` cancelable post-queue Power Countdown dialog.
- [x] `4.4` Implement opt-in **Rust-side** Desktop Clipboard Monitor (`arboard 3.7.0` `default-features = false, features = ["wayland-data-control"]`, OFF by default, `500 ms` debounce, strict `http`/`https`, toast prompt, ZERO `tauri-plugin-clipboard-manager` WebView exposure) + update `check-tauri-security.mjs`.

## M4.5 — Full Verification, 6-Target Release Size Check & Phase 4 Exit

- [ ] `5.1` Execute end-to-end security/chaos tests: ADS/zip-slip/bomb extraction, tampered sidecar refusal, shell-metacharacter hook/media tests, DRM refusal in Chromium E2E, `MpCmdRun`/`clamscan` exit codes, VT hash-only zero-upload proof, secret-leak grep across SQLite & logs, and Portable Mode keychain-untouched check.
- [ ] `5.2` Verify all CI jobs green (including `fuzz-compile` with 3 new targets, 6-target zero-`ring`, Chromium & Firefox E2E) and run `release.yml` (`dry_run=true`) confirming all 6 Tier-1 core desktop installers stay `< 20 MB` with zero bundled `FFmpeg`/`yt-dlp`/`UnRAR`.
- [ ] `5.3` Publish `docs/benchmarks/phase-4-media-baseline.md`, run `openspec-verify-change` on `phase-4-media-and-automation`, export `audit_phase4_exit.txt`, and wait for Architect Phase 4 Exit Sign-Off.
