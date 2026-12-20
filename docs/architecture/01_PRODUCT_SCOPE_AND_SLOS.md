# 01 — Product Scope, Constraints, and Service-Level Objectives (SLOs)

**Status:** Stage 0A Approved (Patched & Locked for Stage 0B)  
**Project Name:** `EASY DOWNLOAD` *(temporary canonical name; isolated repository root: `E:\Projects\Works\Open Source\EASY DOWNLOAD\`)*  
**License:** `MIT OR Apache-2.0` (Dual-licensed permissive core)  
**Rust Edition & MSRV (Locked):** `edition = "2024"`, `rust-version = "1.95"` *(compatible with `tauri 2.13.1` MSRV `1.92`, `rusqlite 0.44.0` MSRV `1.89`, `tokio 1.54.1` MSRV `1.85`; CI verifies both MSRV `1.95` and latest stable `1.100+`)*  
**Local Verified Toolchain:** `rustc 1.100.1` (`2026-11-25`), `cargo 1.100.1`, `node v22.17.0` *(Note: `@fission-ai/openspec@latest` npm requires Node `>= 22.20.0`; Stage 0D will use standalone `openspec.exe` or upgraded Node)*, `npm 8.19.2`, `python 3.11`, `git 2.37.2`

---

## 1. Product Vision & Strategic Differentiation

**Problem Statement:**  
The desktop download manager landscape is fragmented. Internet Download Manager (IDM) remains the benchmark for single-file HTTP reliability, but it is Windows-only, closed-source, visually dated, uses legacy temp-file concatenation (causing slow 99% rebuild freezes and double disk consumption), slams servers with static connection counts (triggering modern WAF `403`/`429` bans), and hooks intrusively into browsers. Modern users consequently juggle four separate tools: IDM/ABDM (HTTP), `yt-dlp` (streaming media), qBittorrent/FDM (torrents), and JDownloader 2 (bulk link grabbing & archive extraction).

**Vision:**  
Build **EASY DOWNLOAD**—a **cross-platform, open-source (`MIT OR Apache-2.0`), daemon-first download manager** engineered in Rust that delivers:
1. **IDM-grade single-file reliability** without IDM's architectural flaws (adaptive concurrency, reduced-copy coalesced positioned writes, instant `O(1)` completion rename, crash-safe verified resume).
2. **Modern web & protocol resilience** (HTTP/1.1 + HTTP/2 + isolated HTTP/3 auto-fallback, manual per-hop redirect security, non-intrusive MV3/Firefox integration, 1-click expired signed-URL refresh).
3. **Clean modular extensibility** via a decoupled `dm-core` + `dm-daemon` architecture serving CLI, Desktop UI, Browser Extensions, and Remote/NAS Web UI without rewriting the core engine.

---

## 2. Blueprint & Technical Audit — Verified Corrections & Refinements

During Stage 0A independent verification and Stage 0A review, the following assumptions in the initial vision blueprint and early notes were stress-tested and locked:

| # | Original Proposal / Assumption | Verified Reality | Locked Architectural Direction |
| :--- | :--- | :--- | :--- |
| 1 | *"Zero-copy pre-allocated random-access writes"* with a RAM ring buffer | **Fact:** User-space TLS decryption (`rustls`), HTTP/2/3 framing, and write-back coalescing into a bounded ring buffer inherently copy payload bytes in user space. True OS zero-copy (`splice`) does not compose with TLS + positioned coalescing. | Reframe accurately as **reduced-copy coalesced positioned I/O** (`bytes::Bytes` slices) with **O(1) zero-copy completion** (atomic same-volume rename—zero temp-file concatenation). |
| 2 | *"Desktop RAM ~40–60 MB"* (Tauri v2) | **Fact:** Calling `window.hide()` in Tauri v2 leaves WebView2/WebKitGTK/WKWebView resident (~80–150 MB). Destroying the window (`window.destroy()`) drops tray-resident RAM to ~10–25 MB + daemon. | Enforce **WebView destroy-on-minimize-to-tray** to meet `< 40 MB` tray-idle SLO, and enforce explicit **active-window UI budget (`< 180 MB`)**. |
| 3 | *"Browser-consistent TLS fingerprinting (`impersonate`)"* | **Fact:** Custom BoringSSL/uTLS impersonation forks add heavy C/C++ maintenance overhead, drift from upstream security patches, and risk violating non-goals around anti-bot bypass. | Use standard, up-to-date `rustls` (TLS 1.3, modern ALPN/ciphers, strict cert validation) + consented browser headers/cookies via Native Messaging. Do **not** fork TLS stacks or bypass CAPTCHAs/Turnstile. |
| 4 | *"Auto-throttle when fullscreen games / Zoom calls detected"* | **Fact:** Global active-window/process inspection is restricted by design on Linux **Wayland** and requires extra permissions on macOS. | Make **cross-platform network RTT / bufferbloat spike probing** the primary adaptive throttle signal; treat OS fullscreen/app detectors as best-effort opt-in plugins per OS. |
| 5 | *"Pre-allocate sparse `.part` file everywhere"* | **Fact:** FAT32 enforces a 4 GiB max file size; FAT32/exFAT lack sparse allocation, causing synchronous multi-second zero-fill stalls on external drives for large files. | Probe filesystem capabilities at destination path: use fast extent/sparse allocation on NTFS/APFS/ext4/XFS/Btrfs, lazy/chunked growth on exFAT, and upfront 4 GiB validation on FAT32. |
| 6 | `rustls` `ring` crypto provider status | **Fact:** **`rustls 0.23.48` officially deprecated `rustls::crypto::ring::default_provider()`** due to lack of post-quantum key exchange (`X25519MLKEM768`), failing `-D warnings` builds. Meanwhile, `quinn 0.11.12` enables `rustls-ring` by default. | Standardize strictly on **`aws-lc-rs`** across the workspace; disable `quinn` default features (`rustls-aws-lc-rs` only) so Cargo never compiles `ring`. |
| 7 | Tauri v2 CVE landscape (`CVE-2026-95623..95627`, `CVE-2026-42184`) | **Fact:** Verified via NVD: `CVE-2026-95623` (`tauri-plugin-http` redirect SSRF), `CVE-2026-95624`/`95625` (`tauri-plugin-updater` downgrade/signature), `CVE-2026-95626` (CSP nonce bypass with `data:`/`blob:`), `CVE-2026-95627` (`tauri-plugin-dialog` recursive FS scope), `CVE-2026-42184` (`is_local_url()` IPC bypass `< 2.11.1`). | Pin `tauri >= 2.13.1`, `tauri-plugin-updater >= 2.12.0`, forbid `tauri-plugin-http` and frontend `tauri-plugin-fs` write scopes, forbid `data:`/`blob:` in `script-src`, and block external navigations via `on_navigation`. |

---

## 3. Target Platforms & License Boundary Policy

### 3.1 Platform Support Matrix

| Tier | Platforms | Architectures | Phase | Key Platform Notes |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1 (Desktop & Core)** | Windows 10/11 | `x86_64`, `aarch64` | Phase 1–2 | NTFS sparse/pre-alloc, `seek_write`, Named Pipes + SID DACL, `Zone.Identifier` ADS MOTW, WebView2. *(Windows `aarch64` builds require VS C++ Clang Compiler `clang-cl` + MSVC Build Tools for `aws-lc-rs`.)* |
| **Tier 1 (Desktop & Core)** | macOS 13+ | `aarch64` (Apple Silicon), `x86_64` | Phase 1–2 | APFS `F_PREALLOCATE`, `write_all_at`, Unix Domain Sockets, `com.apple.quarantine` xattr, WKWebView. *(macOS WKWebView does not support custom `data_directory` paths—portable mode isolates daemon/DB/config in `./data/` and documents the WKWebView profile caveat.)* |
| **Tier 1 (Desktop & Core)** | Linux (X11 & Wayland) | `x86_64`, `aarch64` | Phase 1–2 | ext4/Btrfs/XFS `fallocate`, `write_all_at` (optional gated `io_uring`), UDS (`0600`), `user.xdg.origin.url` xattr, WebKitGTK, native `.desktop` |
| **Tier 2 (Headless/Remote)** | Linux / Docker / NAS | `x86_64`, `aarch64` | Phase 6 | Headless `dm-daemon` + authenticated HTTPS/WSS Web UI + CLI/TUI |

### 3.2 Strict License Compatibility Policy
- **Core Workspace (`dm-*`, Desktop App, Browser Extension):** `MIT OR Apache-2.0`.
- **Allowed Core Crate Licenses (enforced via `cargo-deny`):** `MIT`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `CC0-1.0`, `Unicode-3.0`, `Zlib`, `BSL-1.0` (Public Domain SQLite).
- **Strictly Prohibited in Core Binary / Installer:** Copyleft (`GPL-*`, `AGPL-*`, `LGPL-*` static linking) and proprietary/attribution-restricted UI licenses (e.g., Slint GPLv3/Royalty-Free, UnRAR).
- **Isolated Optional External Sidecars (Phase 4+):** `yt-dlp` (source Unlicense, PyInstaller binaries bundle GPLv3+ components), `FFmpeg` (LGPLv2.1+ or GPLv2+), and external extractors (`7z`/UnRAR) are **never linked into Rust binaries or bundled in the core MIT/Apache installer**. They are strictly optional, user-installed or user-consented external binaries invoked across an OS process boundary with explicit license disclosure.

---

## 4. Non-Functional Requirements & Measurable SLO Budgets (Locked)

| Metric / Dimension | Target SLO | Measurement & Verification Method |
| :--- | :--- | :--- |
| **Headless Daemon Idle RAM** | `< 25 MB` RSS | Single-process `WorkingSet64` (Windows) / RSS (Linux, macOS) after startup with 0 active downloads. |
| **Desktop Minimized-to-Tray Idle RAM** *(Option 1 aligned)* | `< 40 MB` combined de-duplicated RAM (tray host + daemon) | WebView window destroyed (`window.destroy()`) on tray minimize (`wv_max = 0`, `conhost_max = 0`). Measured via cross-platform de-duplicated metric (**Windows `WorkingSetPrivate`**, **Linux `PSS`**, **macOS `phys_footprint`**), always reporting raw `sum(WorkingSet64)` and `PrivateMemorySize64` alongside for full transparency. |
| **Desktop Active Window RAM** *(locked)* | `< 180 MB` combined de-duplicated RAM | Open main UI displaying virtualized list of 50,000 history rows + 4 active downloads (Windows `WorkingSetPrivate` / Linux `PSS` / macOS `phys_footprint`, with raw `sum(WorkingSet64)` printed alongside). |
| **Desktop Installer Size** | `< 20 MB` (compressed installer) | Measured for MSI/NSIS, DMG, AppImage/DEB/RPM excluding optional `yt-dlp`/FFmpeg sidecars. |
| **Peak Network Throughput** | Saturate `>= 1 Gbps` (`>= 125 MB/s`) on loopback/LAN benchmark | Reproducible local mock-server benchmark (1 GB & 10 GB fixtures) vs `aria2` and Chrome. |
| **Per-Download Write Buffer Memory** | Bounded `<= 16 MB` default (`<= 32 MB` configurable max) | Enforced by fixed-capacity write-back ring buffer with backpressure on worker streams. |
| **Disk Thrashing Prevention** | Coalesced aligned writes (`256 KB`–`1 MB` flush granularity) | Verified via `strace`/ETW write syscall count and IOPS on HDD & SSD targets. |
| **100% Completion Latency** | `O(1)` atomic rename (`< 50 ms` on same volume) | Zero temp-file concatenation; verified on 10 GB file on NTFS/APFS/ext4. |
| **Crash Recovery Integrity** | `0` silent byte corruptions; uncheckpointed window `<= 8–16 MB` | `SIGKILL` / `TerminateProcess` fault-injection loops + SHA-256 comparison against reference fixture. |
| **History Search Latency** | `< 50 ms` p95 | SQLite FTS5 query across `50,000+` synthetic download records. |
| **UI Scroll Performance** | `60 fps` smooth scrolling | Virtualized table rendering `50,000+` history records (Phase 2). |

---

## 5. Explicit Non-Goals (Out of Scope)

1. **No DRM circumvention** (no Widevine, PlayReady, FairPlay, or encrypted stream decryption).
2. **No paywall, login-wall, or CAPTCHA / anti-bot bypassing** (no automated Cloudflare Turnstile/reCAPTCHA solving or TLS-stack forgery).
3. **No OS/browser DLL injection or Enterprise Policy registry hacks** (never trigger *"Managed by your organization"* in Chromium browsers).
4. **No built-in torrent search engines, indexers, or piracy scrapers**.
5. **No telemetry, analytics phoning home, adware, or bundled installer offers**.
6. **No automatic uploading of user files** to third-party antivirus/cloud services (VirusTotal integration in Phase 4 is strictly opt-in and hash-only).

---

## 6. Phased Product Scope Matrix (Blueprint Fidelity)

Every capability from the product vision is accounted for with explicit Phase 0 boundary contracts so no later phase requires rewriting `dm-core`:

| Capability Area | P1: Core + Daemon + CLI | P2: Desktop UI | P3: Browser Ext | P4: Media & Bulk | P5: Multi-Protocol | P6: Remote & Plugins |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| **Adaptive HTTP/1.1 & HTTP/2 + Isolated H3 Auto-Fallback** | ✅ Core | UI controls | Handoff | — | — | — |
| **Dynamic In-Half Splitting + Tail Hedging + Priority Scheduler** | ✅ Core (incl. Head+Tail mode) | Live segment map | — | Media preview use | Multi-mirror use | — |
| **Coalesced Positioned Disk Writer + O(1) Rename + Crash Recovery** | ✅ Core | Progress/alerts | — | — | — | — |
| **SQLite WAL + FTS5 Permanent Ledger + Portable Mode** | ✅ Core | Search/tags/re-link | — | — | — | Remote DB access |
| **BLAKE3/SHA-256/512/MD5 Verification + OS MOTW** | ✅ Core | UI badges | — | Sibling `.sha256` + opt-in AV/VT hash | — | — |
| **Per-Download Proxy (HTTP/SOCKS5) & Manual Per-Hop Redirects** | ✅ Core | Per-domain UI | Cookie/Header sync | — | DoH + NIC binding | — |
| **Smart Routing Rules, Filename Templates, Deduplication** | Trait + Config | ✅ Visual Rule UI | Auto-apply | — | — | — |
| **Scheduling, Time Curves & Adaptive Bufferbloat Throttling** | Limiter primitive | ✅ Scheduler + RTT throttle | — | Post-queue hooks | — | — |
| **Desktop UX (Tray Unload, Toast Mode, Drop Basket, `Ctrl+K`)** | — | ✅ Core | — | — | — | — |
| **MV3/Firefox Ext + Blacklist/Whitelist/Regex + Smart Refresh** | Refresh RPC | — | ✅ Core | Stream sniffer | — | — |
| **HLS/DASH Sniffer + Optional `yt-dlp`/FFmpeg + Sequential Preview** | Head+Tail primitive | Preview trigger | Sniffer badge | ✅ Core | — | — |
| **Visual LinkGrabber (Nested Packages, Sequences) + Safe Auto-Extract** | — | — | Page grab trigger | ✅ Core | — | — |
| **Multi-Mirror / Metalink, BitTorrent + WebSeed, SFTP/S3/HF/GitHub** | `ProtocolDriver` trait | — | — | — | ✅ Core | — |
| **Remote Daemon (Docker/NAS), Web UI, TUI, WASM Plugin SDK** | Versioned IPC API | — | Remote target | — | — | ✅ Core |
