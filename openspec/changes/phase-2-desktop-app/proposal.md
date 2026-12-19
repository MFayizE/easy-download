# Proposal: Phase 2 — Cross-Platform Tauri v2 Desktop Client (Thin IPC Client)

## Why

Phase 1 delivered and verified the headless engine (`ezdl-daemon`) and CLI (`ezdl`) — 11/11 Tier-1 CI green, all Phase 1 SLOs measured (`docs/benchmarks/phase-1-baseline.md`), canonical specs now in `openspec/specs/`. The product's headline promise — an IDM successor that is *pleasant and trustworthy to live in all day* — still has no GUI. Phase 2 adds a high-density native-feeling desktop client that is strictly a **thin IPC client** of the existing, already-hardened `/v1/...` contract, so no engine logic is rewritten and the daemon remains independently runnable (headless / NAS / future browser extension).

The same phase must not regress the project's locked supply-chain posture (zero `ring`, zero `reqwest`, zero `openssl`/`native-tls`). The Tauri updater plugin, as published (`tauri-plugin-updater 2.14.1`), hard-depends on `reqwest ^0.13` and enables `rustls`+`ring` by default; `design.md` §D2 resolves this with verified `cargo tree` evidence.

## What Changes

- Add `apps/desktop/` (Tauri `>= 2.13.1`, Svelte 5 + Vite + TypeScript frontend, Rust backend in `apps/desktop/src-tauri/`) that talks to the daemon **only from Rust** via `dm-ipc` (`client` feature); the WebView never sees sockets, bearer tokens, or raw filesystem paths it did not receive as display data.
- System tray with **mandatory `window.destroy()` on minimize-to-tray** and `WebviewWindowBuilder` restore (tray-idle `< 40 MB` combined RSS), single-instance restore, remembered window geometry, `AppDirectoriesOverride` portable mode (macOS WKWebView caveat documented per ADR-005).
- Strict Tauri security posture: `tauri >= 2.13.1` (fixes `CVE-2026-42184`, patched in `2.11.1`), **no** `tauri-plugin-http`, **no** frontend `tauri-plugin-fs` write scope, CSP without `data:`/`blob:` in `script-src` (`CVE-2026-95626`), `on_navigation` blocking every external URL, dialog results validated Rust/daemon-side (`CVE-2026-95627`), and a **non-downgradable signed-update** flow (`CVE-2026-95624`, `CVE-2026-95625`).
- High-density UI per `docs/design/MASTER.md`: collapsible sidebar, virtualized 50,000-row queue/history table (`@tanstack/svelte-virtual`, `60 fps`), Inspector Drawer with live multi-segment map, `Ctrl/Cmd+K` command palette, silent toast-only mode, optional floating drop basket, Smart Refresh / Relink UX.
- Visual Smart Routing rule editor (CRUD on `/v1/rules`), time-of-day bandwidth speed curves with queue scheduling, and cross-platform RTT/bufferbloat adaptive throttling (primary signal; no window-spy hacks).
- Fix a Phase 1 minor defect found during this JIT review: `pause_all()` in `crates/dm-daemon/src/orchestrator.rs` clears the in-memory pending queue and pauses running tasks but leaves *queued* rows as `Queued` in SQLite and emits no `StateChanged`, so UIs show stale state and the pause is not durable.
- Add `.github/workflows/release.yml` (tag-triggered, least-privilege, SHA-pinned, MSI/NSIS/DMG/AppImage/DEB/RPM, `SHA256SUMS`, `actions/attest` SLSA provenance, `< 20 MB` installer gate) and a `frontend-ci` job in `ci.yml` (`tsc --noEmit`, lint, unit tests, `npm audit --audit-level=high`, Tauri CSP/capability assertions).

**Explicit Non-Goals (deferred or permanently out of scope):**
- Browser extension / `ezdl-native-host` (Phase 3); media/yt-dlp/FFmpeg/LinkGrabber/auto-extract (Phase 4); BitTorrent/Metalink/SFTP/S3/HF/DoH (Phase 5); remote Web UI, TUI, WASM plugins (Phase 6).
- **Mobile** (`tauri-mobile` skill and Android/iOS targets) — never installed or built.
- Custom title bar / window chrome, OS-global hotkeys, in-app browser, telemetry/analytics, remote fonts or CDNs, glassmorphism/vibrancy.
- Any engine change beyond the `pause_all()` correction and any `/v1/...` **additions** strictly required by the UI (listed in `design.md` §D7 as *candidate* additive endpoints, each subject to Architect approval); no breaking `/v1` changes.
- Linux packaging beyond AppImage/DEB/RPM (Flatpak/Snap deferred); Windows ARM64 and Linux ARM64 installers are **best-effort** artifacts in Phase 2 (see `design.md` §D8).
- Permanently out of scope (unchanged): DRM/CAPTCHA/paywall bypass, TLS-impersonation, DLL injection, telemetry.

## Capabilities

### New Capabilities
- `tauri-desktop-shell`: Thin Rust-side `dm-ipc` client, daemon lifecycle supervision, tray `window.destroy()` + restore, single-instance, window geometry, portable mode, Tauri v2 security hardening, and signed non-downgradable update verification.
- `high-density-download-ui`: Svelte 5 virtualized 50 k-row queue/history table, throttled WebSocket bridge with `Lagged` resync, segment-map visualizer, `Ctrl+K` palette, silent toast-only mode, floating drop basket, Smart Refresh/Relink UX, accessibility.
- `routing-scheduling-and-throttling`: Visual routing-rule editor, time-of-day speed curves + queue scheduling, RTT/bufferbloat adaptive throttling, and the `pause_all()` durability fix.
- `desktop-release-and-slos`: Tag-triggered release pipeline with provenance and size gate, `frontend-ci`, and empirical desktop SLO measurement.

### Modified Capabilities
<!-- None. The `pause_all()` correction is specified additively under `routing-scheduling-and-throttling`; no canonical Phase 1 requirement text changes. -->

## Impact

- **Locked ADRs Applied:** ADR-001 (no `reqwest`), ADR-002 (no `ring`/`openssl`/`native-tls`), ADR-005 (Tauri thin shell, tray-destroy, portable mode, security hardening), ADR-009 (workspace boundaries — see §D3: `apps/desktop/src-tauri` is **excluded** from the root workspace with its own lockfile/`deny.toml`); all others unaffected. **No ADR text is modified by this proposal.** Two items require Architect decision and are flagged in `design.md`: **D2** (updater strategy; recommendation: Rust-side signed-manifest verification instead of `tauri-plugin-updater`) and **D3** (workspace exclusion).
- **Target SLOs verified by Phase 2 exit:** tray-idle combined RSS `< 40 MB`; active window (50 k rows + 4 active downloads) `< 180 MB`; compressed installer `< 20 MB` (Win/macOS/Linux); `60 fps` scroll at 50,000 rows; FTS5 history search surfaced end-to-end `< 50 ms` p95 daemon-side (plus `< 100 ms` UI p95); zero high/critical Tauri/npm/crates advisories at release.
- **Toolchain facts (verified live 2026-12-19, see `design.md` §D1):** local `npm 8.19.2` is **below** what the CI/release toolchain should assume; the plan pins Node `>= 22.12` and `npm >= 10.9` (or `pnpm`) — a local upgrade is an Architect-approved prerequisite for M2.1, not performed in this gate.
- **Repository impact:** new `apps/desktop/` tree, `docs/design/MASTER.md`, `.github/workflows/release.yml`, `ci.yml` additions, root `Cargo.toml` `exclude = ["fuzz", "apps/desktop/src-tauri"]`, small `dm-daemon` patch (`pause_all`) with tests. Skills activated this gate (project scope, recorded in `skills-lock.json`): `tauri-architecture`, `tauri-frontend`, `tauri-plugins`, `tauri-release`, `tauri-rust`, `tauri-security`, `tauri-setup`, `tauri-testing` (from `fxckcode/tauri-skills`; `tauri-mobile` deliberately **not** installed), `ui-ux-pro-max`, and `supply-chain-risk-auditor`.
