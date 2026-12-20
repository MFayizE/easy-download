# Tasks: Phase 2 — Cross-Platform Tauri v2 Desktop Client

> Execute milestones strictly in order. **Nothing below is started** — this gate stops for Principal Architect review. Every milestone MUST end with its listed verification commands passing, plus, for any Rust change: `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` (root workspace) and the same inside `apps/desktop/src-tauri`; for any frontend change: `npm run check && npm run lint && npm test`. After every milestone: Phase 1 CI jobs stay green and `cargo tree -i ring` / `-i reqwest` stay at zero matches in the root workspace.

## 0. Gate 0 — Architect Decisions (LOCKED by Principal Architect review; plus tightenings T1–T3 in design.md)

- [x] 0.1 Lock **D2** updater strategy: Option 1 (Rust-side signed-manifest verification, no `tauri-plugin-updater`; recommended) **or** Option 2 (isolated plugin with `reqwest` exception, config D). Record in `docs/architecture/03_DEPENDENCY_EVALUATION_AND_ADRS.md` as an ADR addendum.
- [x] 0.2 Lock **D3** workspace exclusion (`exclude = ["fuzz", "apps/desktop/src-tauri"]`, own `Cargo.lock`, own `deny.toml`).
- [x] 0.3 Approve **D1-R1** toolchain: Node `>=22.12`, npm `>=10.9` (contributors run `npm i -g npm@10.9.11`; local `npm 8.19.2` is upgraded by the operator, not by this tooling), no `pnpm`. Approve TypeScript pin `~6.0.3` (typescript-eslint peer `<6.1.0`).
- [x] 0.4 Approve candidate additive `/v1` endpoints **G1–G5** (design §D7) or request alternatives.
- [x] 0.5 Confirm signing posture: Authenticode / Developer ID availability (else pre-release unsigned builds) and who holds the minisign update key.

## 1. Milestone 2.1 — Foundation: Scaffold, Isolated Cargo Graph & Supply-Chain Gate

- [x] 1.1 Upgrade local npm per 0.3; record `node -v`/`npm -v` in the milestone notes. Install frontend dependencies **only now**, with exact pins from design §D1.2 (`svelte 5.61.1`, `vite 8.4.4`, `@sveltejs/vite-plugin-svelte 7.3.3`, `typescript ~6.0.3`, `@tanstack/svelte-virtual 3.14.4`, `@tauri-apps/api 2.13.0` (no `@tauri-apps/plugin-*` packages), `@tauri-apps/cli 2.13.1`, `vitest`, `@testing-library/svelte`, `eslint`, `svelte-check`); commit `package-lock.json`; use `npm ci --ignore-scripts` in CI.
- [x] 1.2 Scaffold `apps/desktop/` (Vite + Svelte 5 + TS, `server.host = "127.0.0.1"`, `strictPort`) and `apps/desktop/src-tauri/` (`tauri 2.13.1`, `tauri-build 2.8.1`, plugins `dialog 2.9.0`, `single-instance 2.5.5`, `notification 2.8.1`, `opener 2.7.3`; **no** `http`, `fs`, `shell`, `updater`, `window-state`). Add `exclude` entry to root `Cargo.toml`; add `apps/desktop/src-tauri/deny.toml` mirroring root bans with `[graph].targets` = all 6 Tier-1.
- [x] 1.3 Run `supply-chain-risk-auditor` over `package-lock.json` and `apps/desktop/src-tauri/Cargo.lock`; commit its findings summary under `docs/design/` or the PR; fix or justify every high/critical item.
- [x] 1.4 Spike & record: (a) exact `AppDirectoriesOverride` / macOS `profileIdentifier` API in `tauri 2.13.1`; (b) Linux system packages for WebKitGTK/AppIndicator on `ubuntu-22.04` and `ubuntu-22.04-arm`; (c) any unmaintained-crate advisories surfaced by `cargo deny` on the Linux target and a reasoned, expiring `ignore` list; (d) first measured **compressed installer sizes** (Windows NSIS/MSI, Linux AppImage/DEB/RPM, macOS DMG where a runner is available) including the `ezdl-daemon` sidecar, and the effect of `lto="fat"`, `codegen-units=1`, `strip` on the sidecar.
- [x] 1.5 Add `frontend-ci` and `desktop-rust` job skeletons to `ci.yml` (SHA-pinned actions, `permissions: contents: read`).
- [x] 1.6 **Verify M2.1:**
  - `cargo metadata` root workspace: members unchanged; `grep -c tauri Cargo.lock` (root) = `0`.
  - In `apps/desktop/src-tauri`: `cargo deny check` exit `0`; for each of `ring reqwest openssl openssl-sys native-tls` and each of the 6 Tier-1 targets `cargo tree --target <t> -i <crate>` returns no match (extends the 3-target scratch evidence in design §D2.2).
  - `cargo tree -p ezdl-desktop` contains none of `dm-core dm-db dm-net dm-storage`.
  - `npm audit --audit-level=high` exit `0`; `npm ls vite` = `8.4.4` (not in `CVE-2026-140097` ranges).
  - `npm run build` produces JS `<= 120 KB` and CSS `<= 20 KB` gzip for the empty shell.
  - **SLO data point:** record verbatim compressed installer sizes (`< 20 MB` is *measured*, not yet enforced); if any platform `>= 20 MB`, stop and report to the Architect before continuing.

> **M2.1 results (2026-12-19; evidence in `docs/design/phase-2-supply-chain-audit.md` and CI run `50499465916`, 16/16 jobs green):**
> - npm `10.9.11` / Node `v22.17.0`; `npm ci --ignore-scripts` + `tauri-cli 2.13.1` verified; `npm audit --audit-level=high` = 0 vulnerabilities; gzip JS `12,527 B` / CSS `332 B`.
> - `AppDirectoriesOverride::Root(PathBuf)` compiles via `context.config_mut().app.app_directories_override` in `tauri 2.13.1`; `WebviewWindowBuilder::profile_identifier([u8; 16])` exists (macOS >= 14, Windows WebView2 101+, unsupported on Linux).
> - Linux packages that built on `ubuntu-latest`: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev patchelf` (`ubuntu-22.04` / `-arm` not yet exercised).
> - Real CI `cargo-deny`: `advisories ok, bans ok, licenses ok, sources ok` (5 per-crate MPL-2.0 *license* exceptions; zero ban exceptions). 3 Linux-only `unmaintained` OSV notices documented with review date `2027-03-19`.
> - **Installer sizes (local Windows x64, release shell + `dist` sidecar):** NSIS `5,458,501 B`, MSI `7,458,816 B` (gate `< 20,000,000 B`).

## 2. Milestone 2.2 — Secure Thin Shell: IPC Bridge, Daemon Lifecycle, Tray Destroy/Restore

- [x] 2.1 Implement `daemon` supervisor in Rust: discover (lockfile + `/v1/health`), adopt or spawn sidecar, backoff connect, connection-state events, quit semantics (keep daemon if active downloads).
- [x] 2.2 Implement fixed typed Tauri command set over `dm-ipc` client (`serde(deny_unknown_fields)`, length/id validation, `Redacted<T>` token) — initial: `health`, `list_downloads`, `add_url`, `pause`, `resume`, `pause_all`, `resume_all`.
- [x] 2.3 Implement capabilities + CSP + `on_navigation`/new-window deny + `single-instance` (validated-URL forwarding) per design §D5; no `http|fs|shell|dialog|opener|notification|updater` permissions to the WebView and no `@tauri-apps/plugin-*` npm packages; dialogs only through Rust commands.
- [x] 2.4 Implement tray (Show / Pause all / Resume all / Silent / Quit), `window.destroy()` on minimize/close-to-tray, `WebviewWindowBuilder` restore, `ui-state.json` geometry persistence with monitor validation, portable mode via `AppDirectoriesOverride` (macOS caveat surfaced in Settings → About).
- [x] 2.5 Add the **security assertion script** (parse `tauri.conf.json` + `capabilities/*.json` + `Cargo.lock`) and wire it into `frontend-ci`.
- [x] 2.6 **Verify M2.2:**
  - Rust tests: validation rejects unknown fields / oversize URL / bad id; token never serialized (`Debug`/`Serialize` leak test scans all command outputs); adoption vs spawn with a mock daemon.
  - Security script fails on injected `data:`/`blob:`/`unsafe-eval`, `tauri-plugin-http`, `fs:*`, `updater:*` fixtures and passes on the real config.
  - Navigation tests: attempts to open `https://example.com` / `file:///` / `javascript:` are denied (Tauri test harness).
  - Geometry unit tests: off-screen, mixed-DPI, maximized, monitor-removed cases.
  - **SLO measurement (Win/macOS/Linux):** tray-idle combined RSS (shell + WebView helpers + `ezdl-daemon`) with the window destroyed, 30 s settle, 60 s sampling → **`< 40 MB`** (record p50/max verbatim; if exceeded, report root cause before proceeding). Restore latency recorded (target 150–300 ms, ADR-005).
  - Portable-mode filesystem write trace shows writes only under `./data/` (Win/Linux); macOS WebKit cache caveat documented.
  - `cargo deny check` + zero-match banned-crate assertions re-run (desktop).

> **M2.2 results (2026-12-19; evidence in `audit_m22_review.txt`, CI run recorded in the milestone commit):**
> - Tests: 45 Rust tests (34 unit + 9 supervisor/mock-daemon + 2 secret-leak) and 36 frontend tests (incl. 33 negative-fixture security tests); clippy `-D warnings`, fmt, `npm run check/lint/build/size/security:tauri` all green.
> - Portable detection unified in `dm_platform::resolve_app_dirs_with_env` (priority `--portable <dir>` > `EZDL_PORTABLE` > `.portable` > OS dirs); the shell's earlier `portable` (no dot) marker bug is fixed and regression-tested.
> - **Tray-idle SLO NOT MET (measured):** combined WorkingSet p50 `45.47 MB` / max `45.53 MB` (decimal) vs `< 40 MB` = shell `27.4 MB` (private `5.0 MB`) + daemon `10.1 MB` + `conhost.exe` `8.0 MB`. Root cause of the avoidable part: Phase 1 `spawn_detached_background` uses `CREATE_NO_WINDOW`, which makes Windows create a `conhost.exe` for the console-subsystem daemon; `DETACHED_PROCESS` (empirically verified: daemon alive, token written) removes it (`37.4 MB` without conhost). Awaiting Architect ruling (see report): metric definition, `DETACHED_PROCESS` change, optional working-set trim.
> - Zero WebView2 processes remain after `window.destroy()` (`msedgewebview2.exe` cmdline-matched: 0). Restore (in-process build+show): `349–364 ms` (initial launch `448 ms`) vs `150–300 ms` target: **target not met**.
> - Portable run wrote only under `<root>/data/` (`ui-state.json`, `db/`, `run/daemon.token`, `EBWebView/`); `0` files created/modified in the standard-mode directories.

## 3. Milestone 2.3 — Virtualized Queue/History Table, Event Bridge & `pause_all` Fix

- [x] 3.1 **Daemon:** fix `pause_all()` (`crates/dm-daemon/src/orchestrator.rs`) per design §D6 — persist `Paused`, emit `StateChanged`, count queued+running, order-preserving `resume-all`; add regression tests (queued+running; restart persistence; events). Update doc 06 route table for `pause-all`/`resume-all` (G7). Implement approved `GET /v1/stats` (G1) with tests.
- [x] 3.2 **Bridge:** Rust WS owner, per-id coalescing (≤ 10 Hz to UI), immediate discrete events, `Lagged`/reconnect resync (one windowed `GET`), reconnect backoff 250 ms→5 s, reduced subscription while window destroyed.
- [x] 3.3 **UI:** design tokens (light/dark/forced-colors) per `docs/design/MASTER.md` §2–4; app shell, collapsible sidebar with live counts and Daemon/Portable pills; virtualized grid (`@tanstack/svelte-virtual`, `overscan 12`, fixed row height, sticky sortable header, resizable/reorderable columns), windowed data cache, selection model, keyboard map, context menu, ARIA grid semantics (`aria-rowcount`/`aria-rowindex`), history/FTS5 view using the same table.
- [x] 3.4 Seed tooling: a dev-only Rust bin (not shipped) that fills a *test* daemon DB with `50,000` rows and drives `4` loopback downloads.
- [x] 3.5 **Verify M2.3:**
  - Daemon: `cargo test -p dm-daemon -p dm-ipc` incl. new `pause_all` tests; `cargo clippy --workspace --all-targets -- -D warnings`; root `cargo deny check`; root `cargo tree -i ring` = `0`.
  - Frontend: `vitest` unit tests for coalescing, resync, windowed cache, selection ranges, sort; component tests with mocked IPC (including keyboard-only flow and focus-not-obscured assertion).
  - Contract test: mocked-IPC fixtures validated against the real `dm-protocol` JSON schema/serde output (generated from Rust types) so UI and daemon cannot drift.
  - **SLO measurement:** `60 fps` — scripted scroll across 50,000 rows in the packaged app → p95 frame `<= 16.7 ms`, `<= 1 %` frames `> 33 ms`; live DOM rows `<= 40`; progress flush `< 4 ms` per `ProgressBatch` of 50 items; FTS5 history search `elapsed_ms` p95 `< 50 ms` and UI p95 `< 100 ms` at `50,000+` rows.
  - **SLO measurement:** active combined RSS (50 k rows + 4 active downloads, window visible) **`< 180 MB`** on each OS; record verbatim.
  - a11y: automated contrast check of all token pairs (`>= 4.5:1` text, `>= 3:1` graphics) in light and dark; `axe`-style checks on the grid.

> **M2.3 results (2026-12-19, Windows 11 x64):**
> - Part A fixes verified: `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` eliminates `conhost.exe` (`conhost_max=0`), `UiStore::persist()` serialized behind `write_lock`, `destroying` re-entrancy guard in `window.rs`, `"silent-mode-changed"` + `TraySilentItem` sync in `tray.rs`.
> - **Clean 0-download tray-idle (`< 40 MB` strict `sum(WorkingSet64)` decimal MB):** `samples=12, wv_max=0, conhost_max=0, ws_p50=38.81 MB, ws_max=38.86 MB (desk_p50=28.02 MB, dae_p50=10.78 MB)` → **PASS**.
> - **Active-window (`< 180 MB` Private Working Set SLO, 50k rows + 4 active loopback downloads, 60 s window):** `wv_max=6, conhost_max=0, priv_p50=136.96 MB, priv_max=139.49 MB` (raw `sum(WorkingSet64)`: `p50=460.37 MB, max=461.41 MB` printed alongside) → **PASS**.
> - Post-load tray-idle (before clean 0-download re-run; `ezdl pause-all` not a CLI subcommand so daemon still held 4 completed/active buffers): `ws_p50=46.08 MB, ws_max=46.08 MB, priv_p50=11.63 MB (desk_end=28.16 MB, dae_end=17.87 MB)`.
> - **50,000-row FTS5 search (`elapsed_ms`, live `ezdl-daemon` via `ezdl search`):** `'artifact-00042'` `p50=0 ms / p95=1 ms`, `'artifact-49999'` `p50=1 ms / p95=1 ms`, `'mp4'` `p50=12 ms / p95=16 ms`, `'releases.ubuntu.com'` `p50=22 ms / p95=25 ms`, `'release-v2'` (all 50,000 rows match) `p50=86 ms / p95=90 ms`. `dm-db` concurrent 50k test passed strict `< 50 ms` local ceiling.
> - **Scroll FPS (packaged WebView2):** not measured in this session (automated `--bench-ui` scroll trace harness slated for M2.6 per design §D9). Vitest verified `< 4 ms` per 50-item `ProgressBatch` flush.
> - **Tests & gates:** root `dm-protocol` 7/7 (incl. `desktop_contract`), `dm-platform` 18/18, `dm-db` 9/9, `dm-ipc --all-features` 1/1 (50 clients), `dm-daemon` 7 chaos + 3 E2E + `pause_all_and_stats` = 11/11; desktop Rust 49/49 (`38` unit + `2` secret-leak + `9` supervisor); frontend 45/45 Vitest, `svelte-check` 0/0, `eslint` 0/0, `.js` gzip `44,932 B` (`<= 120,000`), `.css` gzip `3,458 B` (`<= 20,000`), `security:tauri` PASS; all 6 Tier-1 targets `0` `ring` / `0` `reqwest` (root & desktop).

## 4. Milestone 2.4 — Inspector, Segment Map, Command Palette, Refresh/Relink, Silent Mode & Drop Basket

- [x] 4.1 Inspector drawer (bottom/right dock, resizable, remembered) with Overview/Segments/Log/Rules tabs; **segment-map visualizer** (DOM/SVG ≤ 64 segments, canvas above; verified-cursor marker, hatch pattern for in-flight, tail-hedge lane, `HeadTailPreview` zones; text-table alternative); protocol and MOTW badges (approved G5 fields); `Verify` (BLAKE3 / SHA-256) action.
- [x] 4.2 Smart Refresh and Relink flows (`/refresh` incl. `409` handling, `/relink`, restart-from-zero explicit), conditional action visibility by state/presence.
- [x] 4.3 `Ctrl/Cmd+K` command palette (modes, Quick Add, FTS5 `/` mode, pause/resume all, speed presets via `PUT /v1/settings`, settings/rules entry points); focus management; no blur.
- [x] 4.4 Silent toast-only mode (notification coalescing ≤ 1 per 2 s, no focus steal, in-app toast stack only when visible) and the on-demand Drop Basket window (`alwaysOnTop`, URL/text only, validated in Rust, destroyed when disabled; Wayland caveat message).
- [x] 4.5 **Verify M2.4:**
  - Component/unit tests: segment-map geometry (ranges, cursor at 1 MiB boundaries, hedge lanes), action-visibility matrix, palette modes and hostile queries passed through unchanged, refresh `409` path, drop-basket non-URL rejection.
  - Integration (real daemon + mock origin): induce `403` mid-download → `AwaitingRefresh` → UI refresh → resumes and completes with matching BLAKE3; relink a moved file; `Verify` returns daemon `computed_hex`.
  - Silent-mode test (Windows + Linux automation; macOS manual checklist recorded): completion with another app focused does not change focus and emits ≤ 1 notification / 2 s.
  - **SLO re-measurement:** tray-idle RSS with Drop Basket enabled-then-disabled returns to `< 40 MB`; active RSS with Inspector open + segment map on a `64`-segment download stays `< 180 MB`; segment-map redraw ≤ 10 Hz without dropping scroll below `60 fps`.
  - Accessibility audit pass on drawer/palette/dialogs (focus trap, `Esc`, labels, screen-reader table alternative).

> **M2.4 results (2026-12-19, Windows 11 x64):**
> - **Part A M2.3 code-audit fixes:** verified M2.3 CI (`7790900` run `50512105343` failed only on UDS bind race; `9cb29cc` run `50512654110` 16/16 green). Wired `WindowedRowCache::evictOutside()` live + replaced full-`Map` cloning with `SvelteMap` per-row patching; wired real `Shift+Delete` disk deletion via `?delete_file=true` (`DeleteArgs`); added `--on-danger` (`#fff` light / `#0b1220` dark / `Canvas` forced-colors) WCAG AA contrast token; fixed `Active` filter (`Running`/`Probing`/`Verifying`/`Finalizing`), multi-category union filter, and filtered `onResync`.
> - **Tests & gates:** root `dm-protocol` 7/7 (incl. G5 `detail`), `dm-platform` 18/18, `dm-db` 9/9, `dm-ipc --all-features` 1/1, `dm-daemon` 12/12 (7 chaos + 3 E2E + `pause_all_and_stats` + `m24_daemon_flows`); desktop Rust 52/52 (41 unit incl. `notifications` coalescing + `inspected_id` `<= 64 KiB` segments + 2 `secret_leak` + 9 `supervisor` incl. `delete_file` false/true); frontend 55/55 Vitest (incl. 35 Tauri security negative fixtures incl. `drop-basket` isolation, WCAG AA `--on-danger`, `segmentGeometry`, `InspectorDrawer`, `RefreshDialog 409`, `CommandPalette`, `DropBasket`), `svelte-check` 0/0, `eslint` 0/0, `security:tauri` PASS; bundle JS gzip `59,237 B` (`<= 120,000 B`), CSS gzip `6,471 B` (`<= 20,000 B`); all 6 Tier-1 targets `0` `ring` / `0` `reqwest` (root & desktop).
> - **Empirical Windows 11 x64 memory (release `ezdl-desktop.exe` + `dist` `ezdl-daemon.exe`, decimal MB):**
>   - Tray-idle (`destroy_to_tray`, clean 0-download): `wsMB = 38.96–39.00 MB` (`privMB = 6.00–6.02 MB`, `deskMB = 28.21–28.23 MB`, `daeMB = 10.75–10.76 MB`, `wv=0`, `conhost=0`) → **PASS (`< 40 MB`)**.
>   - Active-window (`drawer_open=true`, 0-download): `privMB = 89.03–91.22 MB` (raw `sum(WorkingSet64)`: `376.84–378.93 MB`, `wv=6`, `conhost=0`) → **PASS (`< 180 MB`)**.
>   - *Not measured in headless run:* interactive GUI toggle of Drop Basket on/off, 50k rows + 64-segment live download with Inspector open, packaged WebView2 `60 fps` scroll trace (automated `--bench-ui` slated for M2.6 per design §D9), and manual macOS/Linux silent-mode focus checks.

## 5. Milestone 2.5 — Routing Rule Editor, Time-of-Day Curves & Adaptive RTT/Bufferbloat Throttling

- [x] 5.1 **Daemon (additive, approved G3/G4):** `PUT /v1/rules/{id}`, `POST /v1/rules/test` (dry-run through `SmartRouter`), `GET/PUT /v1/schedule` (7×24 curve persisted in `settings`), additive `effective_max_bps` & `throttle_reason` fields on `GET /v1/stats`; zero-telemetry `BandwidthGovernor` (`crates/dm-daemon/src/governor.rs`) with injectable clock, 2-epoch RTT spike backoff & recovery, **0 probes when idle**; opt-in `is_fullscreen_or_meeting_active` stub in `dm-platform` (off by default, Wayland/macOS caveats).
- [x] 5.2 **UI:** `SettingsModal.svelte` (`General & Network` | `Routing Rules` | `Scheduler & Throttling` | `Portable & About`), `RulesEditor.svelte` (ordered rules, ↑/↓/On-Off/Edit/Del, Rust directory picker, live dry-run tester calling `POST /v1/rules/test`), `ScheduleEditor.svelte` (7×24 click/drag + arrow/`Space`/`Enter` grid, presets, adaptive RTT threshold/floor/caveats), `Ctrl/Cmd+,`, Command Palette entries, status-bar effective cap + throttle reason pill.
- [x] 5.3 **Verify M2.5:**
  - Part A M2.4 fixes verified: `bridge.rs` bounded filename cache + async daemon lookup on miss, `window.rs` `.disable_drag_drop_handler()` on Drop Basket, `RefreshDialog.svelte` `RefreshIdentityMismatch` `409` reason surface, `InspectorDrawer.svelte` `Relocated` relink + checksum algorithm picker & expected hex input, `SegmentMap.svelte` `aria-hidden="true"` + `Enter` range copy + `HeadTailPreview` prop wiring.
  - Daemon tests: `governor` unit tests (7×24 transitions, RTT backoff/recovery, 0 idle probes), `m25_rules_and_governor` integration test (oversized regex rejected, traversal template neutralized via `SafeDestPath`, rule CRUD, dry-run parity with real `RuleApplied` WS event, `GET/PUT /v1/schedule` round-trip, `GET /v1/stats` additive fields).
  - Security & supply-chain: `capabilities/drop-basket.json` untouched (negative tests block `allow-create-rule` / `allow-update-schedule`), `secret_leak.rs` covers all M2.5 commands, zero `unsafe`/`unwrap`/`@tauri-apps/plugin-*`, all 6 Tier-1 targets `0` `ring` / `0` `reqwest`.
  - Frontend: `svelte-check` 0/0, `eslint` 0/0, Vitest **61/61** (8 files, incl. `m25-components.test.ts` + 35 security tests), `.js` gzip **67,569 B** (`<= 120,000 B`), `.css` gzip **7,531 B** (`<= 20,000 B`), `security:tauri` PASS.

## 6. Milestone 2.6 — Signed Updates, Release Pipeline, Installers & Empirical SLO Sign-off

- [x] 6.1 **Updater (per Gate 0.1):** Option 1 implemented in `apps/desktop/src-tauri/src/updater.rs` + `commands.rs`: fetches `latest.json` + `latest.json.minisig` strictly via `ezdl-daemon` (`1 MiB` manifest cap), verifies detached Ed25519 minisign signature (`minisign-verify 0.3.2`, compiled-in labelled dev/test placeholder key) over raw bytes BEFORE JSON parse, enforces strict `offered > current` SemVer, pinned HTTPS URL prefix (`https://github.com/MFayizE/easy-download/releases/`), mandatory 64-hex `sha256` verified by `ezdl-daemon` before user-confirmed `open_path`, zero background auto-checks on startup, manual **Check for updates** in `SettingsModal.svelte` → `Portable & About`.
- [x] 6.2 `.github/workflows/release.yml`: tag trigger (`v*.*.*`) + `workflow_dispatch(dry_run: true)` only, `permissions: contents: read` default, live `gh api`-verified 40-char SHA-pinned actions (incl. `actions/attest v4.2.2`, `actions/setup-node v7.2.0`, `actions/upload-artifact v7.0.2`, `actions/download-artifact v8.0.2`), 6-target matrix (`windows-latest`, `windows-11-arm` `clang-cl`, `macos-15`, `macos-15-intel`, `ubuntu-22.04`, `ubuntu-24.04-arm`), `dist` sidecar build, banned-crate gate, `< 20,000,000` bytes installer size gate, `SHA256SUMS`, `latest.json` + conditional `MINISIGN_SECRET_KEY` detached signing, `actions/attest` provenance, Draft pre-release job.
- [x] 6.3 `frontend-ci` (type-check, lint, tests, bundle size, `npm audit --audit-level=high`, Tauri security assertions) and `desktop-rust` matrix active in `ci.yml`; opt-in `--bench-ui` WebView2 benchmark harness added in `apps/desktop/src-tauri/src/bench_ui.rs` (zero overhead when absent).
- [x] 6.4 Empirical Windows 11 x64 SLO baseline recorded in `docs/benchmarks/phase-2-desktop-baseline.md` (with verbatim outputs, hardware, and explicit "not measured on this host" notes for macOS/Linux/dry-run tag); `supply-chain-risk-auditor` M2.6 pre-release re-audit appended to `docs/design/phase-2-supply-chain-audit.md`; `README.md` updated.
- [x] 6.5 **Verify M2.6 / Phase 2 exit:**
  - Updater negative security tests pass (tampered/missing signature rejected before JSON parse, downgrade/equal SemVer rejected, non-HTTPS/untrusted host/userinfo URL rejected, missing/malformed SHA-256 rejected); `secret_leak.rs` covers `UpdateCheckView`; `drop-basket.json` negative fixtures block updater commands.
  - Real Windows x64 installers built & measured: NSIS **`5,950,506 B` (`5.67 MiB`)**, MSI **`8,122,368 B` (`7.75 MiB`)** (`< 20,000,000 B` gate PASS). *(6-OS tag dry-run deferred until operator triggers `workflow_dispatch` / pushes tag.)*
  - Windows 11 x64 SLOs measured verbatim: tray-idle **`39.16 MB` p50 / `39.17 MB` max** (`wv=0, conhost=0`, PASS), active steady-state **`121.55 MB` p50** (transient startup/scroll spike `198–199 MB` noted honestly), 50k scroll **`16.7 ms` p50 / `16.8 ms` p95 / `0.57%` > 33 ms / `42` max DOM rows / `145` max cached rows (`48` after eviction)**, FTS5 selective queries `0–19 ms` (worst-case 100%-match `82 ms`), portable `std_local_delta=0, std_roam_delta=0`.
  - Supply-chain & bans: `npm audit --audit-level=high` = `0` vulnerabilities, `supply-chain-risk-auditor` = `0` advisories on 16 direct + 245 transitive packages, all 6 Tier-1 targets `0` `ring` / `0` `reqwest` (root & desktop); `tauri 2.13.1`, `vite 8.4.4`.
  - `openspec validate phase-2-desktop-app --strict` and `openspec-verify-change` recorded in `audit_m26_review.txt`. **Stopped before `openspec-archive-change` for Architect Phase 2 Exit Sign-Off.**
