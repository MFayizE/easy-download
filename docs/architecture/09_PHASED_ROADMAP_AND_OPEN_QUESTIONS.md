# 09 — Phased Implementation Roadmap, JIT Gates & Open Questions

**Status:** Stage 0C Approved (Locked)  
**Project:** `Downdeck` (`downdeck` / `downdeck-daemon` / `downdeck-native-host`)  
**Repository:** `MFayizE/downdeck`

---

## 1. Master 8-Phase Roadmap

Each phase is strictly gated by measurable exit criteria tied back to [01_PRODUCT_SCOPE_AND_SLOS.md](01_PRODUCT_SCOPE_AND_SLOS.md). Detailed designs for Phases 2–6 are authored **Just-In-Time (JIT)** as OpenSpec change proposals at the start of their respective phase, building cleanly on the Phase 0 trait & IPC contracts without rewriting `dm-core`.

```mermaid
flowchart LR
    P0["Phase 0: Architecture & OpenSpec Setup (Complete)"] --> P1["Phase 1: Core Engine + downdeck-daemon + downdeck CLI (MVP) (Complete)"]
    P1 --> P2["Phase 2: Cross-Platform Tauri v2 Desktop App"]
    P2 --> P3["Phase 3: Browser Extension (WXT), Native Host, LinkGrabber v1 & Smart Refresh"]
    P3 --> P4["Phase 4: Media Sidecars, LinkGrabber & Safe Auto-Extract"]
    P4 --> P5["Phase 5: Multi-Protocol (BT, Metalink, SFTP, S3, HF, DoH)"]
    P5 --> P6["Phase 6: Remote NAS/Docker Web UI, TUI & WASM Plugins"]
    P6 --> P7["Phase 7: Native Media Engine & v1.1 Pack"]
    P7 --> P8["Phase 8: Downdeck Rebrand & UI Overhaul"]
```

---

### Phase 0 — Research, Foundational Architecture & Phase 1 Executable Spec *(Complete)*
- **Entry Criteria:** Vision blueprint & project constraints defined.
- **Deliverables:**
  - All 9 Tier-1 foundational docs (`docs/architecture/01..09`) approved & ADRs 001–009 locked.
  - Dedicated git repository initialized in `Downdeck\`.
  - OpenSpec initialized (`openspec/config.yaml` populated with locked stack, MSRV `1.95`, license `MIT OR Apache-2.0`, SLOs) and Phase 1 MVP OpenSpec change proposal (`proposal.md`, `design.md`, `specs/`, `tasks.md`) approved (Stage 0D).
- **Technical Dependencies:** Local `openspec` binary (`openspec.exe` or Node `>= 22.20.0`).
- **Top Risks & Mitigations:** Over-engineering Phase 0 before writing code -> strictly cap Phase 0 at Tier-1 boundary contracts + Phase 1 OpenSpec proposal; defer UI/Extension/Media deep designs to JIT gates.
- **Exit Criteria:** Human sign-off on Stage 0C docs and Stage 0D Phase 1 OpenSpec proposal.

---

### Phase 1 — Core Engine, Local Daemon & Thin CLI (MVP) *(✅ Complete & Verified — 2026-12-19)*
- **Status:** Signed off by Principal Architect; 11/11 GitHub Actions CI jobs green across all 6 Tier-1 targets (MSRV `1.95.0`, `cargo-deny`, `cargo-audit`, fuzz-compile, 0 `ring`, 0 `reqwest`); OpenSpec change archived as `phase-1-core-engine-mvp`. Empirical results: [`docs/benchmarks/phase-1-baseline.md`](../benchmarks/phase-1-baseline.md). The entry below is the locked Stage 0C plan and is intentionally left unmodified.
- **Entry Criteria:** Stage 0D Phase 1 OpenSpec proposal approved.
- **Specialist Skills Activated:** `full-stack-skills/rust-skills` (`rust-testing`, `rust-unsafe-ffi`, `rust-cargo-build`, `rust-code-review`, `rust-style-clippy`, `rust-documentation`, `rust-semver`, `rust-web`); `trailofbits/skills` (`rust-review`, `property-based-testing`, `static-analysis`, `differential-review`, `post-patch-validation`, `agentic-actions-auditor`, `cargo-fuzz`, `address-sanitizer`, `coverage-analysis`, `fuzz-harness-writing`; evaluate `cargo-mutants`).
- **Concrete Deliverables:**
  - 9-crate acyclic Cargo workspace (`dm-protocol`, `dm-platform`, `dm-core`, `dm-net`, `dm-storage`, `dm-db`, `dm-ipc`, `dm-daemon` -> `downdeck-daemon`, `dm-cli` -> `downdeck`), `deny.toml`, and `.github/workflows/ci.yml`.
  - `dm-net`: `SecureConnector` (connect-time SSRF + proxy-mode target validation, HTTP CONNECT + `fast-socks5 1.0.0`, `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier`), manual per-hop redirect engine (`CVE-2026-64684`), isolated `quinn 0.11.12` + `h3 0.0.9` + `h3-quinn 0.0.12` (`250 ms` Happy Eyeballs + 30-min circuit breaker).
  - `dm-core`: Adaptive Concurrency Controller (EWMA `+10%` delta, AIMD backoff, `1 MiB` in-half splitting, tail hedging, `NormalSegmented` / `Sequential` / `HeadTailPreview`), Smart Router + filename/template sanitizer, Smart Refresh protocol.
  - `dm-storage`: `16 MiB` bounded coalescing positioned disk writer, FS capability probing (NTFS `FSCTL_SET_SPARSE`, APFS `F_PREALLOCATE`, ext4 `fallocate`, exFAT lazy, FAT32 4 GiB fail-fast), `blake3::hazmat` `< 1 ms` Merkle fold, OS MOTW, TOCTOU-safe non-clobbering rename + Windows Defender lock retry.
  - `dm-db`: `rusqlite >= 0.44.0` (SQLite `3.55.0`), single-writer actor + read pool, FTS5 sanitized search, `W1–W6` crash recovery, portable mode, permanent *Relocated / Missing* ledger.
  - `dm-ipc` + `downdeck`: Unix UDS (`0700`/`0600`) + custom Windows `NamedPipeListener` (`axum::serve::Listener`, SID DACL, RAII `LocalFree`, concurrent rotation), 256-bit bearer token, full `/v1/...` HTTP + WebSocket API, full `downdeck` CLI.
  - `benches/` reproducible benchmark suite (`BENCH-01`..`BENCH-07`) & Phase 1 `cargo-fuzz` targets.
- **Technical Dependencies:** Rust `1.95` + `1.100+`, Windows ARM64 VS `clang-cl` in CI.
- **Top Risks & Mitigations:**
  - `h3 0.0.9` server interop edge cases -> isolated behind `HttpTransport` circuit breaker (`H3 -> H2 -> H1.1`).
  - Windows `NamedPipeListener` subtle concurrency/ACL bugs -> dedicated 50-client burst & cross-user ACL integration tests in CI.
  - `blake3::hazmat` edge-case bugs -> mandatory `proptest` equivalence against `blake3::hash()` across all edge file sizes.
- **Quantitative Acceptance Criteria (SLOs):**
  - `downdeck-daemon` idle RSS `< 25 MB` across Win/macOS/Linux.
  - Loopback/LAN throughput `>= 125 MB/s` (`1 Gbps+`) with write buffer `<= 16 MiB`.
  - `10 GiB` finalization latency `< 50 ms` (`O(1)` rename + `< 1 ms` BLAKE3 fold).
  - `0` silent corruptions across `SIGKILL` crash-loop tests (`<= 8–16 MiB` rollback window).
  - `50,000`-row FTS5 search `< 50 ms` p95.
  - `cargo-deny`, `cargo-audit`, `cargo tree -i ring` (0 matches), MSRV `1.95` + Tier-1 matrix green.
- **Exit Criteria:** `openspec-verify-change` passes on Phase 1 MVP; empirical benchmark report committed.

---

### Phase 2 — Cross-Platform Desktop Client (Tauri v2 Thin IPC Client)
- **Entry Criteria:** Phase 1 archived in OpenSpec; `/v1/...` IPC & WebSocket contract stable.
- **JIT Gate & Skills Activated:** Author Phase 2 OpenSpec proposal (`desktop-app` & `MASTER.md` design system); activate `fxckcode/tauri-skills`, `nextlevelbuilder/ui-ux-pro-max-skill` *(strictly constrained to high-density native desktop utility ergonomics—no SaaS marketing/glassmorphic templates)*, and `trailofbits/skills` -> `supply-chain-risk-auditor` (npm).
- **Concrete Deliverables:**
  - `apps/desktop/` (Tauri v2 `>= 2.13.1`, pinned `tauri-plugin-updater >= 2.12.0`, zero `tauri-plugin-http`, zero frontend `tauri-plugin-fs` write scope, strict CSP forbidding `data:`/`blob:`, `on_navigation` external URL block).
  - High-density virtualized queue & 50,000-row FTS5 history table (`60 fps`), live segment map visualizer, silent toast-only mode, optional floating drop basket, `Ctrl+K` command palette, remembered window geometry, visual Smart Routing rule editor, time-of-day speed curves & cross-platform RTT/bufferbloat adaptive smart throttling.
  - System tray with **mandatory `window.destroy()` on minimize-to-tray** + `WebviewWindowBuilder` restore; portable mode via `AppDirectoriesOverride`.
  - Release workflow (`.github/workflows/release.yml`) with Authenticode/Developer ID signing, `SHA256SUMS`, and `actions/attest` SLSA provenance.
- **Top Risks & Mitigations:** Linux WebKitGTK Wayland quirks -> test Wayland + XWayland on Fedora/Ubuntu runners early; macOS WKWebView `data_directory` limit -> document clearly and isolate daemon/DB/config in `./data/`.
- **Quantitative Acceptance Criteria (SLOs):**
  - Minimized-to-tray combined RSS `< 40 MB`; active window (50k rows + 4 active downloads) `< 180 MB`.
  - Compressed desktop installer `< 20 MB` (Win/macOS/Linux).
  - `60 fps` scroll on 50,000-row table; zero high/critical Tauri CVE regressions (`CVE-2026-42184`, `95623..95627`).
- **Exit Criteria:** Cross-platform installers built, signed, verified against SLOs, and Phase 2 OpenSpec archived.

---

### Phase 3 — Browser Integration & 1-Click Smart Refresh *(Milestones 3.1–3.5 implemented — pending final Architect sign-off & archive)*
- **Status (M3.5, 2026-12-20):** All 10 crates + WXT MV3 extension (`apps/extension`) + LinkGrabber v1 + 1-click Smart Expired-Link Refresh + store-listing drafts (`docs/release/phase-3-store-listings.md`) implemented and verified. Empirical results recorded in [`docs/benchmarks/phase-3-browser-baseline.md`](../benchmarks/phase-3-browser-baseline.md). Deferred follow-ups carried forward: private-window opt-in, Snap/Flatpak portal bridge, nested LinkGrabber v2 packages (Phase 4), Firefox desktop manual/CI runner checks (`S1`/`S2`/`S8`/`S9`), and Brave macOS/Linux manifest path (`S7`).
- **Entry Criteria:** Phase 2 desktop client & daemon Smart Refresh RPC verified (**met**: Phase 2 archived).
- **JIT Gate & Skills Activated:** OpenSpec change `phase-3-browser-integration` authored (Gate 2); project-scope skills `extension-create`, `extension-dev`, `extension-manifest`, `extension-analyze`, `extension-test`, `extension-ui` from `quangpl/browser-extension-skills` (upstream is Chrome-centric — Firefox/Native Messaging facts come from MDN/Chromium/Edge docs and source) plus the already-installed OpenSpec, Trail of Bits and Rust skills. (`GoogleChrome/modern-web-guidance` was not used: the Chrome documentation was read directly.)
- **Concrete Deliverables (locked — see ADR-009 addendum, ADR-010..016 in `03`, contract in `06 §5.1`, threats T1–T14 in `07 §2.5`):**
  - **`downdeck-native-host`** (crate `dm-native-host`, 10th workspace crate; measured prototype `987,136 B`): strict `u32`-LE framing with `2 MiB`/`512 KiB` limits and duplicate-key rejection, closed typed protocol v1, caller verification, `abort_handoff`, header/URL sanitizer; depends only on `dm-protocol` + `dm-ipc` (`client`) + `dm-platform` (+ `serde`, `serde_json`, `tokio`, `url`, `thiserror`).
  - **Explicit, opt-in registration:** `downdeck native-host install|uninstall|status` + four Desktop commands; per-user Chrome/Edge/Brave/Firefox/Chromium targets; Standard mode copies the host to a stable dir, Portable mode registers beside `.portable`; nothing written implicitly.
  - **`apps/extension/`** (WXT `0.21.5` + Svelte 5 + Vite 8.4.4, own lockfile, MV3 on **both** Chromium and Firefox): manual mode by default; opt-in auto-capture through optional `webRequest`/`cookies`/`<all_urls>`; positive-GET method cache; **commit-after-confirm** with `abort_handoff`; fail-open on every failure; default-deny cookie handoff via trusted hosts or per-action consent; `incognito: "not_allowed"`.
  - **LinkGrabber v1** (single-page capture under `activeTab`, presets/regex/time-sliced filters, dedup, numeric sequence generator `<= 5,000`, chunked batch send) and **1-Click Expired Signed-URL Smart Refresh**.
  - Additive daemon hardening: header denylist + limits (`G-P3-1`) and origin-trimmed cross-origin `Referer` (`G-P3-2`).
  - **Replaced roadmap item:** the earlier "modifier bypass/force keys (`Alt` / `Ctrl+Alt`)" is **replaced** by a global toggle, a per-site toggle, and a `10 s` one-shot "Bypass next download" (modifier keys would require a persistent all-sites content script).
- **Browser matrix (Q5):** Tier A Chrome, Edge, Firefox; Tier B Brave (Windows verified locally, macOS/Linux resolved empirically in M3.4); Tier C best-effort via `--manifest-dir` — Chromium, Vivaldi, Opera, **Zen (demoted from "supported" — no verified manifest location)**, LibreWolf, Waterfox; Unsupported with diagnostics — Snap, Flatpak, Safari, mobile.
- **Top Risks & Mitigations:** MV3 service-worker idle termination -> stateless worker, on-demand native port, `60 s` alarm; `POST`/one-time URLs -> positive-GET evidence + commit-after-confirm; duplicate downloads -> `abort_handoff`; credential leakage -> default-deny consent, host allowlist, memory-only daemon headers; WXT defaults (Firefox MV2, `minimum_chrome_version` leak) -> gates R-1/R-14; Brave macOS/Linux path contradiction -> M3.4 empirical test.
- **Exit Criteria:** all Phase 3 exit criteria in the OpenSpec `tasks.md` M3.5 (zero banned crates in the host on 6 targets, fail-open with SHA-256 equality and no orphan jobs, POST/one-time corpus 0 mishandled, no registration writes without explicit install, installers `< 20 MB`, manual matrix complete, `openspec validate --strict` clean).

### Phase 4 — Media Streams, Visual LinkGrabber & Safe Post-Download Automation *(Milestones 4.1–4.5 implemented — pending final Architect exit sign-off & archive)*
- **Status (M4.5, 2026-12-20):** All 11 workspace crates (adding `crates/dm-postproc`), pure-Rust safe archive extractor (`CVE-2026-58052` ADS + MOTW propagation), `SecretVault` (OS stores + Portable RAM-only), opt-in external `.rar`/`yt-dlp`/`FFmpeg` sidecars, post-download automation (sibling checksums, local AV, hash-only VT v3, `argv` hooks, scrubbed webhooks, session-only power action), network-free stream sniffer + LinkGrabber v2, and Desktop Sidecars/Automation/Preview/Power/`arboard` clipboard UI implemented and verified (`ci.yml` `21/21` GREEN `50632741425`, live 6-target `release.yml` dry-run `50633274041` with all native installers `6.36–11.85 MB` and zero bundled sidecars). Empirical report: [`docs/benchmarks/phase-4-media-baseline.md`](../benchmarks/phase-4-media-baseline.md).
- **Entry Criteria:** Phase 3 extension + `HeadTailPreview` scheduler primitive proven (**met**: Phase 3 archived).
- **JIT Gate & Skills Activated:** Author Phase 4 OpenSpec proposal (`media-and-automation`); activate `n0an/ffmpeg-skill`.
- **Concrete Deliverables:**
  - Non-intrusive browser toolbar HLS (`.m3u8`) / DASH (`.mpd`) / progressive stream detector.
  - Managed optional external sidecar bridge for **`yt-dlp`** + **`FFmpeg`** (strict `argv` execution, zero shell interpolation, explicit GPL/LGPL license consent, SHA-256 binary verification) supporting lossless MP4/MKV/WebM remuxing, chapters, subtitles, thumbnails, and live DVR capture.
  - Instant media preview workflow (trigger VLC/mpv once `MediaPreviewReady` Head+Tail zones complete).
  - Visual LinkGrabber **v2**: nested packages, clipboard monitor, and gallery pagination. *(LinkGrabber v1 — single-page capture, presets/regex filters, deduplication, and a bounded numeric URL sequence generator `<= 5,000` — moved to **Phase 3** by decision Q4.)*
  - Safe auto-extraction (`.zip`, `.7z`, `.tar.zst`, optional external `.rar` helper) enforcing zip-slip containment, symlink rejection, decompression bomb caps, **`CVE-2026-58052` NTFS ADS stream rejection** (`:Zone.Identifier:$DATA` / `::$DATA`), and mandatory MOTW propagation to all extracted files.
  - Post-download `argv`-only hooks/webhooks, sibling `.sha256`/`SHA256SUMS` auto-fetch, and opt-in local AV CLI / hash-only VirusTotal lookup.
- **Exit Criteria:** Security test suite (zip-slip, zip-bomb, `CVE-2026-58052`, command-injection metacharacters) 100% green; core installer remains `< 20 MB` and `MIT OR Apache-2.0`.

---

### Phase 5 — Multi-Protocol & Developer / AI Cloud Drivers *(Complete — 10/10 approved, archived 2026-12-21, exit commit `5b3b03c`, archive `3b5b24d`)*
- **Status (M5.5, 2026-12-21):** 12th acyclic crate `crates/dm-protocols` (`roxmltree 0.21.3` Metalink, modular `librqbit-*` BitTorrent + native BEP-19 WebSeed + BEP-27 + pad isolation + MOTW, pure-Rust `russh 0.66.2` / `russh-sftp 4.0.0` SFTP with app-owned `known_hosts` & TOFU, `suppaftp 13.1.0` FTPS with TLS default & passive-channel SSRF/NIC guards, zero-SDK S3 SigV4 / HF Hub LFS / GitHub Releases & LFS), `hickory-resolver 0.26.4` DoH with `BoundTokioRuntimeProvider`, cross-platform NIC binding & fail-closed VPN kill-switch, 11-kind write-only `SecretVault`, additive `/v1` IPC/CLI, and Desktop UI implemented (`librqbit-dht`, `librqbit-utp`, `librqbit-dualstack-sockets` deferred fail-closed to preserve zero-ignore `cargo audit --deny warnings`). Empirical baseline: `docs/benchmarks/phase-5-multi-protocol-baseline.md`.
- **Entry Criteria:** Phase 1–4 `ProtocolDriver` & `DnsResolver` traits proven in production.
- **JIT Gate:** Author Phase 5 OpenSpec proposal (`multi-protocol`).
- **Concrete Deliverables:**
  - Multi-Mirror Swarming & Metalink (`.meta4` / `.metalink`) pulling chunks simultaneously from healthy mirrors.
  - BitTorrent / Magnet / BEP-19 WebSeed driver (modular `librqbit-*` sub-crates, `Apache-2.0`; `dht`/`utp` deferred fail-closed for `RUSTSEC-2026-0293`/`0543`).
  - `SFTP` / `FTPS`, `S3` / `R2` / `GCS` presigned & bucket driver, **Hugging Face Hub** (`hf://` LFS-compatible 302 CDN route with `X-Linked-Etag` SHA-256; native Xet CAS xorb reconstruction deferred), and **GitHub Releases / Git LFS** support.
  - Pluggable DNS-over-HTTPS (`hickory-resolver`) + cross-platform NIC binding (`SO_BINDTODEVICE` Linux / `IP_BOUND_IF` macOS / `IP_UNICAST_IF` Windows) with VPN interface kill-switch.
- **Exit Criteria:** Integration & security tests (including `fuzz_metalink_xml`, `fuzz_torrent_bencode`, and VPN interface drop kill-switch) green.

---

### Phase 6 — Remote Deployment (Docker/NAS), Web UI, TUI & Sandboxed WASM Plugin SDK *(Implemented, `M6.1`–`M6.7` — OpenSpec change `phase-6-remote-and-plugins`; signed off and archived 2026-12-22)*
- **Entry Criteria:** Phase 5 complete (met: archived `3b5b24d`); `/v1/...` API proven across CLI, Desktop, and Extension.
- **JIT Gate:** Phase 6 OpenSpec proposal `phase-6-remote-and-plugins` (ADR-027…033, threats `T29`–`T43`, locked `OQ-6.1`–`OQ-6.16`, patches `P1`–`P8`).
- **Concrete Deliverables (as locked at Gate 1/2):**
  - Authenticated remote daemon mode (`--listen-remote`, TLS-only via `rustls`/`aws-lc-rs`, scoped Argon2id API keys, deny-by-default per-route scope table, strict `Origin` handling, CSRF, auth rate limiting, `--trusted-proxy-cidrs`, `--remote-dest-root` jail) — **default off; default daemon opens no TCP socket**.
  - Same-origin embedded Web UI (`apps/web`, feature `web-ui`) + terminal TUI (`downdeck tui`) + `downdeck --remote` (`--pin-sha256`, env-only token) consuming `/v1/...` + WebSocket events.
  - Digest-pinned `gcr.io/distroless/cc-debian13:nonroot` multi-arch OCI images (`linux/amd64`, `linux/arm64`) with SLSA provenance + SBOM, and hardened `packaging/systemd/` templates.
  - Sandboxed WASM Plugin SDK: out-of-process `downdeck-plugin-host` (13th crate `dm-plugins`, `wasmi 2.0.6`, `EnforcedLimits::strict()`, fuel + memory caps, zero WASI, signed + approved plugins); `wasmtime 48.x` LTS was held as a fallback and not needed.
  - Phase 5 follow-up folds: non-HTTP `resume` (Metalink/torrent/SFTP/FTPS/FTP), UDP tracker dual-stack fallback, read-only `GET /v1/downloads/{id}/peers` + Web/Desktop peers view. Still deferred: `librqbit-dht` (`RUSTSEC-2026-0543`), `librqbit-utp` (`RUSTSEC-2026-0293`), magnet BEP-9 metadata fetch.
- **Milestones:** `M6.1` remote core + Phase 5 folds · `M6.2` `downdeck --remote` · `M6.3` `apps/web` + peers · `M6.4` `downdeck tui` · `M6.5` OCI + systemd · `M6.6` WASM plugins (spike-gated) · `M6.7` exit.
- **Exit Criteria:** Hostile WASM plugin containment tests, remote auth rate-limit / CSRF / scope-matrix tests, Docker ARM64/x64 smoke tests passing; Desktop installers `< 20 MB` unchanged; all banned-crate/`h3`/`audit`/`deny` gates green with and without the new features.

### Phase 7 — Native Media Engine & v1.1 Pack *(Implemented, `M7.1`–`M7.6` — OpenSpec change `phase-7-native-media-and-ux`; signed off and archived 2026-12-23)*
- **Entry Criteria:** Phase 6 complete (met: archived `4217767`).
- **JIT Gate:** ADR-034…039, threats `T44`–`T51`, rulings `OD-7.1`–`OD-7.6`, refinements `RF-1`–`RF-4`. Research: [12_PHASE_7_NATIVE_MEDIA_AND_UX_RESEARCH.md](12_PHASE_7_NATIVE_MEDIA_AND_UX_RESEARCH.md).
- **Milestones:**
  - `M7.1` container base spike `S7.5`, then the native HLS/DASH engine
  - `M7.2` Deno and `yt-dlp` updates, extension badge and picker
  - `M7.3` `curl` import, recent folders, slow-download explanation, metered networks
  - `M7.4a` `--base-path`, installable Web UI, `allowed_hosts`; `M7.4b` hand-off, `downdeck mcp`
  - `M7.5` minisign, receipts, space check, `overflow_dir`, package-manager files
    - Part A connected the six steps after a download (checksum file, antivirus scan, VirusTotal lookup, extraction, user hook, webhooks). Before `M7.5` the daemon never called them, although their settings could be changed.
  - `M7.6` exit. Results: [phase-7-native-media-baseline.md](../benchmarks/phase-7-native-media-baseline.md), section 12.
- **Exit Criteria:** supported streams saved without sidecars; `T44`–`T51` tests green; 20 fuzz targets; images `<= 60,000,000 B`; `arm64` `<= 48,504,871 B` (raised by the Architect after `M7.5`); installers `< 20,000,000 B` with at most `1,000,000 B` growth; all standing checks green.

### Phase 8 — Downdeck Rebrand & UI Overhaul *(Implemented, `M8.1`–`M8.4` — OpenSpec change `phase-8-downdeck-rebrand-and-ui`; signed off and archived 2026-12-24)*
- **Entry Criteria:** Phase 7 complete (met: archived `ce66aa3`); no public release tag.
- **JIT Gate:** ADR-040, rulings `R-8.1`–`R-8.5`.
- **Milestones:**
  - `M8.1a` rename of every identifier, without migration; `M8.1b` tokens, icons, font and brand images
  - `M8.2` desktop interface
  - `M8.3` Web UI, extension and terminal
  - `M8.4` exit. Results: [phase-8-downdeck-baseline.md](../benchmarks/phase-8-downdeck-baseline.md).
- **Exit Criteria:** no former name in tracked files; 48 contrast checks; no feature lost; no new Rust crate; installers `< 20,000,000 B` with at most `320,000 B` growth over Phase 7; `amd64` image `<= 60,000,000 B`, `arm64` image `<= 49,000,000 B` (raised by the Architect after `M8.1`); all standing checks green.

---

## 2. Consolidated Open Questions & Risk Register (Pre-Stage 0D)

| ID | Category | Item / Question | Recommended Default | Decision Needed Before |
| :--- | :--- | :--- | :--- | :--- |
| **OQ-01** | **Tooling (Stage 0D)** | OpenSpec CLI setup (`Node v22.17.0` vs standalone Windows binary). | **DECIDED (Stage 0D Authorized):** Install official standalone Windows binary (`irm https://openspec.dev/cli/install.ps1 \| iex`). | **Resolved** |
| **OQ-02** | **Tooling (Stage 0D)** | Project-scoped Phase 0/1 specialist skills (`rust-skills` & `trailofbits/skills`). | **DECIDED (Stage 0D Authorized):** Install ONLY Phase 0/1 skills into `Downdeck\`; defer Phase 2–4 skills to JIT gates. | **Resolved** |
| **OQ-03** | **Git Repo (Stage 0D)** | Dedicated git repository inside `E:\Projects\Works\Open Source\Downdeck\`. | **DECIDED (Stage 0D Authorized):** Run `git init` + clean `.gitignore` inside `Downdeck\`. | **Resolved** |
| **OQ-04** | **Dependencies (Phase 1)** | `fast-socks5 1.0.0` transitive duplicates (`socket2 0.5.10`, `thiserror 1.0.69`). | **APPROVED:** Allowlist those 2 duplicates in Phase 1 `deny.toml`. | **Resolved** |
| **OQ-05** | **Desktop UX (Phase 2)** | Frontend framework inside Tauri v2 (`Svelte 5` vs `SolidJS` vs `React 19` + TanStack Virtual). | Defer final pick to Phase 2 JIT proposal (`Svelte 5` or `SolidJS` favored for tiny bundle & low WebView RAM). | **Phase 2 JIT Gate** |
| **OQ-06** | **Distribution (Phase 2)** | Code signing certificate strategy for Windows Authenticode & macOS Developer ID (open-source org vs personal). | Ship unsigned dev/beta builds with SLSA provenance + `SHA256SUMS` first; add Azure Trusted Signing / SignPath.io (free for OSS) & Apple Developer ID before `v1.0.0`. | **Resolved (Phase 2 Gate 0.5):** unsigned pre-release builds with `SHA256SUMS` + `actions/attest` SLSA provenance until certificates exist (pre-v1.0); maintainer `MFayizE` owns the release minisign key (dev/test pubkey during Phase 2 dev). **Amended by the owner (2026-12-26):** from 0.2.0 on, versions are full releases, still unsigned, and the release notes say so. |
| **OQ-07** | **Browser Integration (Phase 3)** | Q1–Q12 from the Gate 1 audit. | **Resolved (Gate 1 approval 2026-12-20):** Q1 dev key for unpacked/CI only (absent from store zips, gate R-13), gecko ID `downdeck@mfayize.github.io`, dev IDs gated by `cfg(any(debug_assertions, feature = "dev-extension-ids"))`; Q2 `incognito: "not_allowed"`; Q3 manual mode by default, auto-capture via optional `webRequest`/`cookies`/`<all_urls>`; Q4 LinkGrabber v1 in Phase 3, v2 in Phase 4; Q5 browser tiers (Zen best-effort); Q6 default-deny cookies, `Authorization` opt-in per host + per download; Q7 host never sets `allow_private_network`; Q8 10th crate `dm-native-host`; Q9 stable host copy / portable beside `.portable`; Q10 AMO `required: ["none"]` + reviewer disclosure, confirm with AMO before listing; Q11 daemon header backstop + `Referer` trimming (M3.2); Q12 `minimum_chrome_version: "120"` (Chromium only) / Firefox `140.0`. | **Phase 3** |
| **OQ-6.1** | **Phase structure (Phase 6)** | One Phase 6 or split remote from plugins? | **Resolved (Gate 1 approval 2026-12-21):** one Phase 6 (`M6.1`–`M6.7`), WASM plugins last (`M6.6`) behind spike `S6.10`, strictly out-of-process, never in desktop/default daemon. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.2** | **TLS certs (Phase 6)** | Certificate source. | **Resolved:** user PEM (owner-only key) + `downdeck remote cert generate` via `rcgen 0.14.12` (`aws_lc_rs`,`pem`; no `ring`); no ACME. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.3** | **Plaintext bind (Phase 6)** | Non-loopback plaintext policy. | **Resolved:** refuse; loopback plaintext only with `--trust-proxy`; non-loopback only with `--insecure-allow-plaintext-remote` + warning + `insecure:true` + cookie login disabled. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.4** | **Credentials (Phase 6)** | Remote credential type. | **Resolved:** `ddk_<id8>_<secret43>` API keys, Argon2id PHC verifier in SQLite, scoped, revocable, never the local token. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.5** | **Scopes (Phase 6)** | Authorization model. | **Resolved:** deny-by-default static per-route table `read`/`control`/`admin` (+ `local-only`); `admin` needs `--remote-admin`. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.6** | **Web UI origin (Phase 6)** | CORS vs same-origin. | **Resolved:** same-origin embedded `apps/web` behind default-off `web-ui`; empty exact-match CORS allowlist. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.7** | **Web sessions (Phase 6)** | Cookie/CSRF design. | **Resolved:** `__Host-downdeck_session`, in-memory `<=64` sessions, `X-Downdeck-CSRF` + exact `Origin` (incl. login), WS origin+cookie; Safari does not exempt `http://localhost` for `Secure` ⇒ trust-proxy expects HTTPS. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.8** | **Container base (Phase 6)** | Base image. | **Resolved:** `gcr.io/distroless/cc-debian13:nonroot@sha256:<digest>` both arches (arm64 binary needs `GLIBC_2.39`). | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.9** | **Image publishing (Phase 6)** | Registry/provenance. | **Resolved:** GHCR multi-arch on native runners, `actions/attest` + SBOM, version+digest tags, no `latest` pre-v1.0. As shipped: `publish-oci` builds `arm64` under QEMU; native images are tested in `container-ci`. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.10** | **`downdeck --remote` (Phase 6)** | CLI weight/auth. | **Resolved:** feature on; `--token-env` only; HTTPS-only; platform verifier + `--pin-sha256`; no skip-verify. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.11** | **`downdeck tui` (Phase 6)** | TUI placement. | **Resolved:** feature `tui` on (`ratatui 0.30.2`/`crossterm 0.29.0`), refuses non-TTY. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.12** | **WASM runtime (Phase 6)** | wasmi vs wasmtime. | **Resolved:** `wasmi 2.0.6` default in `dm-plugins`/`downdeck-plugin-host`; `wasmtime 48.x` LTS (EOL 2028-08-20, MSRV 1.95) fallback only if `S6.10` demands; zero WASI; Ed25519 + SHA-256 approval. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.13** | **Phase 5 follow-ups (Phase 6)** | Fold into Phase 6? | **Resolved:** fold non-HTTP `resume`, UDP tracker dual-stack, read-only peers view; keep `librqbit-dht`/`-utp` and magnet BEP-9 deferred. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.14** | **systemd (Phase 6)** | Service templates. | **Resolved:** hardened `packaging/systemd/` templates validated with `systemd-analyze security`; `CAP_NET_RAW` documented, off. | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.15** | **Auth rate limiting (Phase 6)** | Brute-force/DoS controls. | **Resolved:** per-IP bucket + lockout, `Semaphore(4)` Argon2, verified-key cache, `>256`-byte pre-reject (P1). | **Phase 6 (resolved at Gate 1 approval)** |
| **OQ-6.16** | **Remote dest jail (Phase 6)** | Path confinement. | **Resolved:** `--remote-dest-root` on all path-bearing routes, symlink-safe (P6). | **Phase 6 (resolved at Gate 1 approval)** |
| **OD-7.1** | **Media crates (Phase 7)** | Which crates may the stream engine use? | **Resolved:** `shiguredo_mp4 =2026.5.0` behind a splitter, guard and two-pass layout; in-house HLS, DASH and TS; Linux baseline 371 crates; assembly `>= 150 MB/s` replaces the 50 ms target for stream jobs. | **Phase 7 (resolved at Gate 1 approval)** |
| **OD-7.2** | **JavaScript runtime (Phase 7)** | Which runtime for `yt-dlp`, and how is it trusted? | **Resolved:** managed Deno `v2.9.9` (minimum `2.8.1`) after a prompt, checked against two hash sources, with an explicit path; user-approved Node `>= 22` or Deno `>= 2.8.1` also accepted. | **Phase 7 (resolved at Gate 1 approval)** |
| **OD-7.3** | **Metered networks (Phase 7)** | Default behaviour and macOS binding? | **Resolved:** off by default, one suggestion, unknown means not metered; `block2 0.6.2` on macOS only, daemon only. | **Phase 7 (resolved at Gate 1 approval)** |
| **OD-7.4** | **MCP server (Phase 7)** | `rmcp` or a thin server? | **Resolved:** thin stdio server for `2025-11-25` and `2026-07-28`; read-only unless `--allow-write`; not in the container. | **Phase 7 (resolved at Gate 1 approval)** |
| **OD-7.5** | **Cookie and PWA (Phase 7)** | Cookie scope under a base path; service worker? | **Resolved:** `__Host-` with `Path=/` and an optional instance suffix; manifest only, no service worker; `manifest-src 'self'`. | **Phase 7 (resolved at Gate 1 approval)** |
| **OD-7.6** | **`arm64` image budget (Phase 7)** | How to stay under 60 MB? | **Resolved:** spike `S7.5` first: `base-nossl-debian13` plus `libgcc_s` and `libz`; gate unchanged; `mcp` excluded. | **Phase 7 (resolved at Gate 1 approval)** |

---

## 3. Tier-1 Architecture Documentation Completeness Check

| Document | Status | Role |
| :--- | :---: | :--- |
| [01_PRODUCT_SCOPE_AND_SLOS.md](01_PRODUCT_SCOPE_AND_SLOS.md) | **Locked** | Product scope, SLO budgets, platform matrix, non-goals, phased matrix |
| [02_SYSTEM_ARCHITECTURE_AND_WORKSPACE.md](02_SYSTEM_ARCHITECTURE_AND_WORKSPACE.md) | **Locked** | 14-layer architecture, 9-crate (10 with Phase 3 `dm-native-host`) acyclic workspace, 10 trait contracts, `dm-platform` matrix |
| [03_DEPENDENCY_EVALUATION_AND_ADRS.md](03_DEPENDENCY_EVALUATION_AND_ADRS.md) | **Locked (ADRs 001–016 ACCEPTED)** | Verified crate/tech evaluations, 2026 CVE/RustSec ledger, formal ADRs |
| [04_CORE_ENGINE_DESIGN.md](04_CORE_ENGINE_DESIGN.md) | **Locked** | `dm-net` transport, AIMD scheduler, `16 MiB` coalesced disk I/O, `blake3::hazmat`, Smart Refresh |
| [05_DATA_PERSISTENCE_AND_HISTORY.md](05_DATA_PERSISTENCE_AND_HISTORY.md) | **Locked** | SQLite WAL schema, FTS5 sanitizer, single-writer actor, `W1–W6` crash proof, portable mode |
| [06_DAEMON_IPC_AND_CLI_CONTRACT.md](06_DAEMON_IPC_AND_CLI_CONTRACT.md) | **Locked** | UDS / Windows `NamedPipeListener`, bearer token, `/v1/...` HTTP+WS API, `downdeck` CLI |
| [07_SECURITY_THREAT_MODEL.md](07_SECURITY_THREAT_MODEL.md) | **Locked** | Trust boundaries, STRIDE matrix, `CVE-2026-58052`/Tauri/SSRF/IPC mitigations, DoS bounds |
| [08_TESTING_BENCHMARK_AND_CICD.md](08_TESTING_BENCHMARK_AND_CICD.md) | **Locked** | 5-tier testing pyramid, `proptest`/fault/fuzz plans, reproducible benchmarks, CI vs Release |
| [09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md](09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md) | **Locked** | 7-phase roadmap, JIT skill/OpenSpec gates, open questions & risk register |
