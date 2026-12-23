# 10 — Phase 4 Media Streams, Archive Extraction & Post-Download Automation Research

**Status:** Gate 2 Locked (Architect approved `OD-4.1`–`OD-4.6` — **no `Cargo.toml` or code changes applied yet**)  
**Date:** 2026-12-20  
**Scope:** Independent live verification against crates.io API, docs.rs, GitHub API, RustSec, and vendor docs for Phase 4 (`phase-4-media-and-automation`).

---

## 1. Live Rust Crate Evaluation (`MSRV <= 1.95`, Permissive License Only)

Every candidate below was verified live against `https://crates.io/api/v1/crates/<name>` on `2026-12-20`.

| Crate | Latest Stable | MSRV | License | Repo / Updated | C / `unsafe` Footprint | Direct `ring`/`openssl`/`reqwest`/`native-tls` | Relevant 2025–2026 Advisories | Recommendation |
| :--- | :---: | :---: | :--- | :--- | :--- | :---: | :--- | :--- |
| **`zip`** | `9.10.0` | `1.89` | `MIT` | `zip-rs/zip2` (`2026-12-18`) | Pure Rust with `default-features = false` + `aes-crypto`, `deflate-flate2`, `bzip2`, `lzma`, `xz` (`zstd` pulls C `zstd-sys`). Includes `windows-sys`. | **None (0)** | `RUSTSEC-2025-0168`, `RUSTSEC-2026-0367..0369`, `0429`, `0546`, `0547` — **patched in `>= 9.0.0`** | **ADOPT** (`9.10.0`, `default-features = false`, custom extractor — never trust bare `.extract()`) |
| **`sevenz-rust2`** | `0.28.0` | `1.93` | `Apache-2.0` | `hasenbanck/sevenz-rust` (`2026-12-11`) | Pure Rust (`aes256`, `bzip2`, `compress`, `ppmd`, `util` defaults; `js-sys` only on wasm) | **None (0)** | `RUSTSEC-2026-0624` (path traversal) — **patched in `>= 0.21.1`** | **ADOPT** (`0.28.0`, custom validated entry writer) |
| **`sevenz-rust`** | `0.6.1` | `1.70` | `Apache-2.0` | `dyz1990/sevenz-rust` (`2024-07-17`) | Pure Rust | **None (0)** | Unmaintained successor exists | **REJECT** (use `sevenz-rust2`) |
| **`tar`** | `0.4.47` | `1.65` | `MIT OR Apache-2.0` | `composefs/tar-rs` (`2026-12-14`) | Minimal Rust (`xattr` opt) | **None (0)** | Avoid `tokio-tar` (`RUSTSEC-2025-0110`/`0111` PAX desync) | **ADOPT** (`0.4.47` inside `spawn_blocking`, strict custom extractor) |
| **`flate2`** | `1.1.11` | `1.67` | `MIT OR Apache-2.0` | `rust-lang/flate2-rs` (`2026-11-06`) | Pure Rust default (`rust_backend` = `miniz_oxide`, `runtime_detection`) | **None (0)** | None direct | **ADOPT** (`1.1.11`, default pure Rust) |
| **`bzip2`** | `0.6.1` | `1.82` | `MIT OR Apache-2.0` | `trifectatechfoundation/bzip2-rs` (`2025-10-16`) | Pure Rust default (`dep:libbz2-rs-sys`) | **None (0)** | None direct | **ADOPT** (`0.6.1`, default pure Rust) |
| **`ruzstd`** | `0.9.1` | `1.87` | `MIT` | `KillingSpark/zstd-rs` (`2026-10-11`) | **100% pure Rust, zero `-sys`** | **None (0)** | `RUSTSEC-2026-0344` (bomb OOM) — **patched in `>= 0.9.1`** | **ADOPT (`OD-4.2`)** for `.tar.zst` (100% pure-Rust default, zero C build dep on all 6 Tier-1 targets) |
| **`lzma-rust2`** | `0.26.1` | `1.85` | `Apache-2.0` | `hasenbanck/lzma-rust2` (`2026-12-11`) | **100% pure Rust, zero `-sys`** (`default-features = false, features = ["std", "xz", "optimization"]`; `docs.rs` confirms `XzReader`, `XzOptions`, `LzmaReader`, `Lzma2Reader`; optional `sha2 ^0.11` matches workspace `0.11.3`) | **None (0)** | None direct | **ADOPT (`OD-4.2`)** for `.tar.xz` (zero C build dep on Windows ARM64/macOS/Linux; omits unused `encoder` & `lzip`) |
| **`zstd`** | `0.14.5` | `1.64` | `BSD-3-Clause` | `gyscos/zstd-rs` (`2026-11-24`) | C `zstd-sys` (requires C compiler on Win ARM64) | **None (0)** | `RUSTSEC-2026-0391/0392/0403/0404` | **NOT ADOPTED (`OD-4.2`)** — pure-Rust `ruzstd` locked |
| **`liblzma`** | `0.4.9` | `1.60` | `MIT OR Apache-2.0` | `portable-network-archive/liblzma-rs` (`2026-10-19`) | C `liblzma-sys` | **None (0)** | None direct | **NOT ADOPTED (`OD-4.2`)** — pure-Rust `lzma-rust2` locked |
| **`xz2`** | `0.1.7` | — | `MIT/Apache-2.0` | `alexcrichton/xz2-rs` (`2022-06-06`) | C `lzma-sys` | **None (0)** | Stale since 2022 | **REJECT** (use `lzma-rust2`) |
| **`lzma-rs`** | `0.3.0` | — | `MIT` | `gendx/lzma-rs` (`2023-01-04`) | Pure Rust | **None (0)** | Stale since 2023 | **REJECT** (use `lzma-rust2`) |
| **`keyring-core` + OS stores** | `1.1.0` | `1.85` | `MIT OR Apache-2.0` | `open-source-cooperative/keyring-core` (`2026-11-20`) | Direct native OS APIs: `windows-native-keyring-store 1.1.0` (MSRV `1.88`), `apple-native-keyring-store 1.0.3` (MSRV `1.85`), `zbus-secret-service-keyring-store 1.0.1` (MSRV `1.88`, **`features = ["rt-tokio-crypto-rust"]`**) | **None (0)** *(when `rt-tokio-crypto-rust` is enabled; `crypto-openssl` pulls `openssl` and is BANNED)* | **Linux D-Bus overlap:** `zbus-secret-service-keyring-store 1.0.1` pins `secret-service 5.2.0` -> `zbus 5.19.0`, pulling the **exact 3 Linux-only `unmaintained` notices** already approved in Phase 2 (`RUSTSEC-2026-0370` `zvariant`, `0371` `zbus_names`, `0372` `zvariant_derive`, review `2027-03-19`). Note: `secret-service 6.0.0` + `zbus 6.8.0` (`MSRV 1.89`, `MIT OR Apache-2.0`, `crypto-rust` pure-Rust `aes`/`cbc`/`sha2`/`hkdf`) are already published; root `ci.yml` currently has zero `--ignore` flags! | **ADOPT** modular `keyring-core` + per-OS stores (pure-Rust crypto). At `M4.2`, check if `zbus-secret-service-keyring-store` upgraded to `zbus 6`; otherwise either use `secret-service 6.0.0` directly behind `SecretVault` or apply the exact Phase 2 Linux-only review-dated ignores in root `ci.yml` |
| **`arboard`** | `3.7.0` | `1.71` | `MIT OR Apache-2.0` | `1Password/arboard` (`2026-10-15`) | `default-features = false, features = ["wayland-data-control"]` (text-only; omits `image-data`/`image`). Windows uses `clipboard-win 5.5.0` (`BSL-1.0`, already allowed in `deny.toml`); Linux Wayland uses `wl-clipboard-rs 0.9.5` (`MIT OR Apache-2.0`); X11 uses `x11rb 0.13`; macOS uses `objc2-app-kit` `NSPasteboard` | **None (0)** | None direct | **ADOPT** strictly inside Rust (`downdeck-desktop` / `dm-platform` opt-in Clipboard Monitor — **zero** `tauri-plugin-clipboard-manager` WebView exposure!) |

> **6-Target Zero-`ring`/Zero-`reqwest` Verification Status:** All selected crates report **0 direct** `ring`/`openssl`/`openssl-sys`/`reqwest`/`native-tls` dependencies in crates.io metadata. Full transitive 6-target verification (`cargo tree --target <tier1> -i ring|reqwest|openssl|native-tls`) and `cargo deny check` will run as a mandatory gate at **M4.1** before merging any `Cargo.toml` edit.

> **`.rar` (and Multi-Volume `.part1.rar`) Policy (ADR-006):** UnRAR is source-available / non-free-modification and **strictly prohibited** from linking or bundling inside `MIT OR Apache-2.0` installers. `.rar` extraction runs **only** via user-installed or user-consented external sidecar (`7z` / `unrar`) invoked strictly via `argv` array (no shell interpolation), enforcing the exact same `CVE-2026-58052` ADS rejection + OS MOTW propagation post-check on extracted output!

---

## 2. Phase 4 Media Skill Check (`n0an/ffmpeg-skill`)

Attempted project-scoped install per authorization:
- `npx --yes skills add https://github.com/n0an/ffmpeg-skill --skill ffmpeg -y` → `No valid skills found. Skills require a SKILL.md with name and description.`
- `npx --yes skills add https://github.com/n0an/ffmpeg-skill/tree/main/ffmpeg -y` → `No valid skills found.`
- **Root cause verified via GitHub API:** `n0an/ffmpeg-skill` uses a Claude Code plugin layout (`.claude-plugin/` + `ffmpeg/SKILL.md`, `7,291 B`, `MIT`, valid YAML frontmatter `name: ffmpeg`), rather than `SKILL.md` at repo root or `skills/ffmpeg/SKILL.md`.
- **Action taken (`OD-4.1` LOCKED):** Left `skills-lock.json` unmodified and **skipped** manual vendoring; upstream MIT FFmpeg remux/muxing recipes are referenced directly in `design.md`.

---

## 3. Managed Optional External Media Sidecars (`yt-dlp` & `FFmpeg`, ADR-006)

- **Core Installer Rule:** Desktop installers MUST stay `< 20 MB` (`MIT OR Apache-2.0`). `yt-dlp` and `FFmpeg` are **never** bundled inside core installers.
- **Discovery & Storage:** Detect existing `PATH` / user-configured binary first; optional explicit user-consented download via `downdeck-daemon` into `<app_data>/sidecars/` (Standard) or `<portable_root>/data/sidecars/` (Portable).
- **Verification:**
  - **`yt-dlp`:** Official GitHub Releases `SHA2-256SUMS` (optional `.sig` GPG verification where present); verify SHA-256 before moving into `sidecars/` with executable permissions.
  - **`FFmpeg`:** Official static builds (e.g., `yt-dlp/FFmpeg-Builds` / `BtbN/FFmpeg-Builds` `checksums.sha256`, `gyan.dev` `.sha256` on Windows); explicit **GPL vs LGPL** license disclosure prompt before download (user chooses/acknowledges).
- **Safe Invocation:** `Command::new(exe).args(&argv)` (zero shell interpolation), mandatory flags `--no-config`, `--no-exec`, `--`, bounded stdout/stderr progress line parser, `CancellationToken` process-tree termination.

---

## 4. Browser Stream Sniffer & DRM Classification (Zero New Permissions)

- **Permissions & Zero-Network Extension Boundary (`R-6` Unchanged):** Uses **ZERO** new required or optional permissions — reuses existing Phase 3 optional `webRequest` + `<all_urls>` grant (`onHeadersReceived` + `onBeforeRequest`). `apps/extension` MUST NOT call `fetch()` or `XMLHttpRequest` (`connect-src 'none'`); it captures ONLY stream URL, MIME, `Content-Length`, `tabId`, page title, and `referrer`.
- **Daemon-Side Manifest Fetch & DRM Classification:** Manifest fetching (`<= 2 MiB`) and DRM scanning run strictly inside `downdeck-daemon` (`dm-net` + `dm-postproc::media::manifest`, fuzzed by `fuzz_hls_dash_manifest`) via the closed native-host RPC `inspect_stream { url, referrer?, headers?, consent }`. *(Since `M7.2` this RPC uses the native stream engine; see doc 06 §5.3.)*
- **Detection Rules:**
  - HLS: `.m3u8` path or `Content-Type` matching `application/vnd.apple.mpegurl` / `application/x-mpegurl`.
  - DASH: `.mpd` path or `Content-Type` matching `application/dash+xml`.
  - Progressive media: `video/*` / `audio/*` responses with `Content-Length >= minStreamBytes` (excluding tiny UI sound/loop assets).
- **DRM Marking (Non-Goal #1 — Zero Circumvention):**
  - HLS: `#EXT-X-KEY` with `METHOD=SAMPLE-AES` + `KEYFORMAT="com.apple.streamingkeydelivery"` (FairPlay) ⇒ marked **`DRM (FairPlay) — Unsupported`**. `METHOD=AES-128` flagged clearly as key-encrypted (supported only when key is openly served on same session; no key extraction hacks).
  - DASH: `<ContentProtection>` with Widevine UUID `edef8ba9-79d6-4ace-a3c8-27dcd51d21ed` / `com.widevine.alpha` or PlayReady UUID `9a04f079-9840-4286-ab92-e65be0885f95` / `MSPR` ⇒ marked **`DRM (Widevine/PlayReady) — Unsupported`**.
- **Storage:** Bounded per-tab LRU in `storage.session` (e.g., max `20` streams/tab, `100` total, evicted on `tabs.onRemoved` / navigation). Zero `content_scripts`, zero floating page overlays.

---

## 5. Local Antivirus CLI & Hash-Only VirusTotal v3

| Mechanism | Invocation / Endpoint | Exit Codes / Headers / Limits | Default |
| :--- | :--- | :--- | :---: |
| **Windows Defender** | `%ProgramFiles%\Windows Defender\MpCmdRun.exe` args: `["-Scan", "-ScanType", "3", "-File", path]` | `0` = Clean / remediated · `2` = Unremediated threat, user action needed, **or** scan error (display honestly as warning/quarantine review — never silently assume clean!) | **OFF** (opt-in) |
| **ClamAV** | `clamscan` / `clamdscan` args: `["--no-summary", "--", path]` | `0` = Clean · `1` = Threat found · `2` = Error (e.g. missing DB/permission) | **OFF** (opt-in) |
| **VirusTotal v3 (hash-only)** | `GET https://www.virustotal.com/api/v3/files/{sha256}` routed through `dm-net` `SecureHttpTransport` | Header `x-apikey` stored in OS keychain / `Redacted<String>`. Free tier: `4 req/min`, `500 req/day`, non-commercial use only (`429` backs off cleanly). **Never uploads any file.** | **OFF** (opt-in) |
