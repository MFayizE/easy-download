# 09 — Phased Implementation Roadmap, JIT Gates & Open Questions

**Status:** Stage 0C Approved (Locked)  
**Project:** `EASY DOWNLOAD` (`ezdl` / `ezdl-daemon` / `ezdl-native-host`)  
**Repository Root:** `E:\Projects\Works\Open Source\EASY DOWNLOAD\`

---

## 1. Master 6-Phase Roadmap

Each phase is strictly gated by measurable exit criteria tied back to [01_PRODUCT_SCOPE_AND_SLOS.md](01_PRODUCT_SCOPE_AND_SLOS.md). Detailed designs for Phases 2–6 are authored **Just-In-Time (JIT)** as OpenSpec change proposals at the start of their respective phase, building cleanly on the Phase 0 trait & IPC contracts without rewriting `dm-core`.

```mermaid
flowchart LR
    P0["Phase 0: Architecture & OpenSpec Setup (Complete)"] --> P1["Phase 1: Core Engine + ezdl-daemon + ezdl CLI (MVP) (Complete)"]
    P1 --> P2["Phase 2: Cross-Platform Tauri v2 Desktop App"]
    P2 --> P3["Phase 3: Browser Extension (WXT) & Smart Refresh"]
    P3 --> P4["Phase 4: Media Sidecars, LinkGrabber & Safe Auto-Extract"]
    P4 --> P5["Phase 5: Multi-Protocol (BT, Metalink, SFTP, S3, HF, DoH)"]
    P5 --> P6["Phase 6: Remote NAS/Docker Web UI, TUI & WASM Plugins"]
```

---

### Phase 0 — Research, Foundational Architecture & Phase 1 Executable Spec *(Complete)*
- **Entry Criteria:** Vision blueprint & project constraints defined.
- **Deliverables:**
  - All 9 Tier-1 foundational docs (`docs/architecture/01..09`) approved & ADRs 001–009 locked.
  - Dedicated git repository initialized in `EASY DOWNLOAD\`.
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
  - 9-crate acyclic Cargo workspace (`dm-protocol`, `dm-platform`, `dm-core`, `dm-net`, `dm-storage`, `dm-db`, `dm-ipc`, `dm-daemon` -> `ezdl-daemon`, `dm-cli` -> `ezdl`), `deny.toml`, and `.github/workflows/ci.yml`.
  - `dm-net`: `SecureConnector` (connect-time SSRF + proxy-mode target validation, HTTP CONNECT + `fast-socks5 1.0.0`, `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier`), manual per-hop redirect engine (`CVE-2026-64684`), isolated `quinn 0.11.12` + `h3 0.0.9` + `h3-quinn 0.0.12` (`250 ms` Happy Eyeballs + 30-min circuit breaker).
  - `dm-core`: Adaptive Concurrency Controller (EWMA `+10%` delta, AIMD backoff, `1 MiB` in-half splitting, tail hedging, `NormalSegmented` / `Sequential` / `HeadTailPreview`), Smart Router + filename/template sanitizer, Smart Refresh protocol.
  - `dm-storage`: `16 MiB` bounded coalescing positioned disk writer, FS capability probing (NTFS `FSCTL_SET_SPARSE`, APFS `F_PREALLOCATE`, ext4 `fallocate`, exFAT lazy, FAT32 4 GiB fail-fast), `blake3::hazmat` `< 1 ms` Merkle fold, OS MOTW, TOCTOU-safe non-clobbering rename + Windows Defender lock retry.
  - `dm-db`: `rusqlite >= 0.44.0` (SQLite `3.55.0`), single-writer actor + read pool, FTS5 sanitized search, `W1–W6` crash recovery, portable mode, permanent *Relocated / Missing* ledger.
  - `dm-ipc` + `ezdl`: Unix UDS (`0700`/`0600`) + custom Windows `NamedPipeListener` (`axum::serve::Listener`, SID DACL, RAII `LocalFree`, concurrent rotation), 256-bit bearer token, full `/v1/...` HTTP + WebSocket API, full `ezdl` CLI.
  - `benches/` reproducible benchmark suite (`BENCH-01`..`BENCH-07`) & Phase 1 `cargo-fuzz` targets.
- **Technical Dependencies:** Rust `1.95` + `1.100+`, Windows ARM64 VS `clang-cl` in CI.
- **Top Risks & Mitigations:**
  - `h3 0.0.9` server interop edge cases -> isolated behind `HttpTransport` circuit breaker (`H3 -> H2 -> H1.1`).
  - Windows `NamedPipeListener` subtle concurrency/ACL bugs -> dedicated 50-client burst & cross-user ACL integration tests in CI.
  - `blake3::hazmat` edge-case bugs -> mandatory `proptest` equivalence against `blake3::hash()` across all edge file sizes.
- **Quantitative Acceptance Criteria (SLOs):**
  - `ezdl-daemon` idle RSS `< 25 MB` across Win/macOS/Linux.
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

### Phase 3 — Browser Integration & 1-Click Smart Refresh
- **Entry Criteria:** Phase 2 desktop client & daemon Smart Refresh RPC verified.
- **JIT Gate & Skills Activated:** Author Phase 3 OpenSpec proposal (`browser-extension`); activate `GoogleChrome/modern-web-guidance` (`chrome-extensions`) and `quangpl/browser-extension-skills` (`extension-create`, `extension-dev`, `extension-manifest`, `extension-analyze`, `extension-test`, `extension-ui`).
- **Concrete Deliverables:**
  - `ezdl-native-host` thin Rust Native Messaging binary (~1–2 MB, depending only on `dm-protocol` + `dm-ipc` client) + per-browser Native Messaging manifest installer (zero enterprise policy hacks).
  - `apps/extension/` built with `WXT 0.21.5` (`MIT`) targeting Chromium MV3 (Chrome, Edge, Brave) + Firefox/Zen.
  - Blacklist + whitelist + regex interception rules (case-insensitive), modifier bypass/force keys (`Alt` / `Ctrl+Alt`), consented cookie/`Referer`/`User-Agent` handoff, and **1-Click Expired Signed-URL Smart Refresh** UX flow.
- **Top Risks & Mitigations:** MV3 Service Worker idle sleep dropping event state -> keep Native Messaging port reconnectable on-demand and store extension rules in `chrome.storage.local`.
- **Exit Criteria:** Automated E2E interception & Smart Refresh tests passing on Chromium + Firefox without triggering browser policy banners.

---

### Phase 4 — Media Streams, Visual LinkGrabber & Safe Post-Download Automation
- **Entry Criteria:** Phase 3 extension + `HeadTailPreview` scheduler primitive proven.
- **JIT Gate & Skills Activated:** Author Phase 4 OpenSpec proposal (`media-and-automation`); activate `n0an/ffmpeg-skill`.
- **Concrete Deliverables:**
  - Non-intrusive browser toolbar HLS (`.m3u8`) / DASH (`.mpd`) / progressive stream detector.
  - Managed optional external sidecar bridge for **`yt-dlp`** + **`FFmpeg`** (strict `argv` execution, zero shell interpolation, explicit GPL/LGPL license consent, SHA-256 binary verification) supporting lossless MP4/MKV/WebM remuxing, chapters, subtitles, thumbnails, and live DVR capture.
  - Instant media preview workflow (trigger VLC/mpv once `MediaPreviewReady` Head+Tail zones complete).
  - Visual LinkGrabber with nested packages, clipboard monitor, URL sequence expansion (`data_[001-500].zip`), gallery pagination, and deduplication.
  - Safe auto-extraction (`.zip`, `.7z`, `.tar.zst`, optional external `.rar` helper) enforcing zip-slip containment, symlink rejection, decompression bomb caps, **`CVE-2026-58052` NTFS ADS stream rejection** (`:Zone.Identifier:$DATA` / `::$DATA`), and mandatory MOTW propagation to all extracted files.
  - Post-download `argv`-only hooks/webhooks, sibling `.sha256`/`SHA256SUMS` auto-fetch, and opt-in local AV CLI / hash-only VirusTotal lookup.
- **Exit Criteria:** Security test suite (zip-slip, zip-bomb, `CVE-2026-58052`, command-injection metacharacters) 100% green; core installer remains `< 20 MB` and `MIT OR Apache-2.0`.

---

### Phase 5 — Multi-Protocol & Developer / AI Cloud Drivers
- **Entry Criteria:** Phase 1–4 `ProtocolDriver` & `DnsResolver` traits proven in production.
- **JIT Gate:** Author Phase 5 OpenSpec proposal (`multi-protocol`).
- **Concrete Deliverables:**
  - Multi-Mirror Swarming & Metalink (`.meta4` / `.metalink`) pulling chunks simultaneously from healthy mirrors.
  - BitTorrent / Magnet / BEP-19 WebSeed driver (`librqbit 9.1.0`, `Apache-2.0`, re-verified at Phase 5 kickoff).
  - `SFTP` / `FTPS`, `S3` / `R2` / `GCS` presigned & bucket driver, **Hugging Face Hub** (`hf://` parallel LFS chunking for 50 GB+ model weights), and **GitHub Releases / Git LFS** support.
  - Pluggable DNS-over-HTTPS (`hickory-resolver`) + cross-platform NIC binding (`SO_BINDTODEVICE` Linux / `IP_BOUND_IF` macOS / `IP_UNICAST_IF` Windows) with VPN interface kill-switch.
- **Exit Criteria:** Integration & security tests (including `fuzz_metalink_xml`, `fuzz_torrent_bencode`, and VPN interface drop kill-switch) green.

---

### Phase 6 — Remote Deployment (Docker/NAS), Web UI, TUI & Sandboxed WASM Plugin SDK
- **Entry Criteria:** Phase 5 complete; `/v1/...` API proven across CLI, Desktop, and Extension.
- **JIT Gate:** Author Phase 6 OpenSpec proposal (`remote-and-plugins`).
- **Concrete Deliverables:**
  - Authenticated remote daemon mode (`--listen-remote` over `rustls` TLS, Argon2id-hashed API keys, strict CORS `Origin` allowlist, auth rate limiting) + official multi-arch Docker images (`linux/amd64`, `linux/arm64`).
  - Responsive Remote Web UI (`apps/web`) + terminal TUI (`ezdl tui`) consuming `/v1/...` + WebSocket events.
  - Sandboxed WASM Plugin SDK (`wasmtime` + deny-by-default WASI capabilities + fuel & linear memory caps) for community extractors, cloud adapters, and post-processors.
- **Exit Criteria:** Hostile WASM plugin containment tests, remote auth rate-limit tests, and Docker ARM64/x64 smoke tests passing.

---

## 2. Consolidated Open Questions & Risk Register (Pre-Stage 0D)

| ID | Category | Item / Question | Recommended Default | Decision Needed Before |
| :--- | :--- | :--- | :--- | :--- |
| **OQ-01** | **Tooling (Stage 0D)** | OpenSpec CLI setup (`Node v22.17.0` vs standalone Windows binary). | **DECIDED (Stage 0D Authorized):** Install official standalone Windows binary (`irm https://openspec.dev/cli/install.ps1 \| iex`). | **Resolved** |
| **OQ-02** | **Tooling (Stage 0D)** | Project-scoped Phase 0/1 specialist skills (`rust-skills` & `trailofbits/skills`). | **DECIDED (Stage 0D Authorized):** Install ONLY Phase 0/1 skills into `EASY DOWNLOAD\`; defer Phase 2–4 skills to JIT gates. | **Resolved** |
| **OQ-03** | **Git Repo (Stage 0D)** | Dedicated git repository inside `E:\Projects\Works\Open Source\EASY DOWNLOAD\`. | **DECIDED (Stage 0D Authorized):** Run `git init` + clean `.gitignore` inside `EASY DOWNLOAD\`. | **Resolved** |
| **OQ-04** | **Dependencies (Phase 1)** | `fast-socks5 1.0.0` transitive duplicates (`socket2 0.5.10`, `thiserror 1.0.69`). | **APPROVED:** Allowlist those 2 duplicates in Phase 1 `deny.toml`. | **Resolved** |
| **OQ-05** | **Desktop UX (Phase 2)** | Frontend framework inside Tauri v2 (`Svelte 5` vs `SolidJS` vs `React 19` + TanStack Virtual). | Defer final pick to Phase 2 JIT proposal (`Svelte 5` or `SolidJS` favored for tiny bundle & low WebView RAM). | **Phase 2 JIT Gate** |
| **OQ-06** | **Distribution (Phase 2)** | Code signing certificate strategy for Windows Authenticode & macOS Developer ID (open-source org vs personal). | Ship unsigned dev/beta builds with SLSA provenance + `SHA256SUMS` first; add Azure Trusted Signing / SignPath.io (free for OSS) & Apple Developer ID before `v1.0.0`. | **Resolved (Phase 2 Gate 0.5):** unsigned pre-release builds with `SHA256SUMS` + `actions/attest` SLSA provenance until certificates exist (pre-v1.0); maintainer `MFayizE` owns the release minisign key (dev/test pubkey during Phase 2 dev). |

---

## 3. Tier-1 Architecture Documentation Completeness Check

| Document | Status | Role |
| :--- | :---: | :--- |
| [01_PRODUCT_SCOPE_AND_SLOS.md](01_PRODUCT_SCOPE_AND_SLOS.md) | **Locked** | Product scope, SLO budgets, platform matrix, non-goals, phased matrix |
| [02_SYSTEM_ARCHITECTURE_AND_WORKSPACE.md](02_SYSTEM_ARCHITECTURE_AND_WORKSPACE.md) | **Locked** | 14-layer architecture, 9-crate acyclic workspace, 10 trait contracts, `dm-platform` matrix |
| [03_DEPENDENCY_EVALUATION_AND_ADRS.md](03_DEPENDENCY_EVALUATION_AND_ADRS.md) | **Locked (ADRs 001–009 ACCEPTED)** | Verified crate/tech evaluations, 2026 CVE/RustSec ledger, formal ADRs |
| [04_CORE_ENGINE_DESIGN.md](04_CORE_ENGINE_DESIGN.md) | **Locked** | `dm-net` transport, AIMD scheduler, `16 MiB` coalesced disk I/O, `blake3::hazmat`, Smart Refresh |
| [05_DATA_PERSISTENCE_AND_HISTORY.md](05_DATA_PERSISTENCE_AND_HISTORY.md) | **Locked** | SQLite WAL schema, FTS5 sanitizer, single-writer actor, `W1–W6` crash proof, portable mode |
| [06_DAEMON_IPC_AND_CLI_CONTRACT.md](06_DAEMON_IPC_AND_CLI_CONTRACT.md) | **Locked** | UDS / Windows `NamedPipeListener`, bearer token, `/v1/...` HTTP+WS API, `ezdl` CLI |
| [07_SECURITY_THREAT_MODEL.md](07_SECURITY_THREAT_MODEL.md) | **Locked** | Trust boundaries, STRIDE matrix, `CVE-2026-58052`/Tauri/SSRF/IPC mitigations, DoS bounds |
| [08_TESTING_BENCHMARK_AND_CICD.md](08_TESTING_BENCHMARK_AND_CICD.md) | **Locked** | 5-tier testing pyramid, `proptest`/fault/fuzz plans, reproducible benchmarks, CI vs Release |
| [09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md](09_PHASED_ROADMAP_AND_OPEN_QUESTIONS.md) | **Locked** | 6-phase roadmap, JIT skill/OpenSpec gates, open questions & risk register |
