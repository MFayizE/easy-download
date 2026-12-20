# Proposal: Phase 3 — Browser Integration (MV3 Extension + Native Messaging Host + Smart Refresh)

## Why

Phase 1 delivered the daemon and CLI; Phase 2 delivered the desktop client and archived. Downloads still *start* in the browser. Phase 3 closes that loop: a Chrome/Edge/Brave/Firefox extension hands eligible downloads to `ezdl-daemon`, turns the daemon's `AwaitingRefresh` state into a one-click "get a fresh link" flow, and offers a zero-injection link grabber — **without** weakening any locked invariant (zero `ring`/`reqwest`/`openssl`/`native-tls` in new binaries, no secret ever reaching web content, no silent writes outside the app's directories, no download ever lost because the manager was offline).

Gate 1 (`audit_phase3_gate1.txt`, approved 2026-12-20) verified the platform facts empirically or from primary sources: a prototype host with the exact planned dependency set is **987,136 B raw / 333,940 B LZMA** with **0** banned crates on all six Tier-1 targets; WXT builds Firefox as **MV2 by default** (silently dropping `optional_host_permissions`) and leaks `minimum_chrome_version` into Firefox manifests; a `DownloadItem` carries **no HTTP method**, so safe `POST` skipping needs a positive-evidence method cache; and a browser download must only be cancelled *after* the daemon has proven it is receiving bytes (**commit-after-confirm**). This change turns those findings and the Architect's locked decisions (Q1–Q12 + 7 mandatory patches) into an executable specification.

## What Changes

- **New root-workspace crate `crates/dm-native-host`** (10th member; lib + `ezdl-native-host` binary): strict length-prefixed JSON framing with hard limits and duplicate-key rejection, a closed typed protocol (`native_protocol_version: 1`), a pure header/URL/consent sanitizer, caller-origin verification, an `abort_handoff`-capable session router over a `DaemonApi` trait (real impl = `dm-ipc` client), and the per-browser registration planner. Depends only on `dm-ipc` (`client`), `dm-protocol`, `dm-platform`, `serde`, `serde_json`, `tokio`, `url`, `thiserror`.
- **Explicit, opt-in registration:** `ezdl native-host install|uninstall|status` (+ four `native_host_*` Desktop commands). Nothing is written at install, first run, or by the extension. Windows registry access is a small safe wrapper in `dm-platform` (+ one `windows-sys` feature flag, no new crate).
- **New `apps/extension/`** (WXT 0.21.5 + Svelte 5 + Vite 8.4.4, own lockfile, `npm ci --ignore-scripts`): MV3 for **both** Chromium (`service_worker`) and Firefox (`scripts`/event page); manual mode by default; opt-in auto-capture through optional `webRequest` + `cookies` + `<all_urls>` host access; classification, positive-GET method cache, commit-after-confirm with `abort_handoff`, fail-open on every error; trusted-host cookie handoff; popup/options UI on `docs/design/MASTER.md` tokens; zero persistent content scripts; LinkGrabber v1; 1-Click Smart Refresh.
- **Additive daemon hardening (M3.2, Q11):** header denylist + CR/LF/NUL + `32`-header / `16 KiB` limits on `POST /v1/downloads` and `/refresh` (G-P3-1); verify/harden cross-origin `Referer` origin-trimming (G-P3-2).
- **Security & release gates:** `check-extension-security.mjs` rules **R-1..R-14** with negative fixtures, `check-token-parity.mjs`, reproducibility job (double build, hash diff), Firefox `web-ext lint`, host forbidden-crate / release-ID gates, extension E2E jobs; `release.yml` additions (host as Tauri `externalBin` + portable archives, `dist-chrome.zip`, `dist-firefox.zip`, deterministic `sources-firefox.zip`, SLSA provenance). Desktop gate script is extended for the second `externalBin` and the four `native_host_*` commands.
- **Docs:** ADR-009 addendum (10th crate) and ADRs 010–016 in `docs/architecture/03`; native protocol + CLI contract + daemon backstop in `06`; TB-A/B/C and threats T1–T14 in `07`; workspace diagram in `02`; roadmap decisions (LinkGrabber split, modifier-bypass replacement, Zen best-effort) in `09`.

**Explicit Non-Goals (Phase 3):**
- Private/Incognito support (needs a daemon "private job" flag; deferred) — `incognito: "not_allowed"`.
- Snap/Flatpak/Safari/mobile browsers (documented unsupported with `status` diagnostics); `flatpak-spawn` wrapper scripts.
- Modifier-key (`Alt`/`Ctrl+Alt`) bypass (requires a persistent all-sites content script) — replaced by global/per-site toggles and a 10 s one-shot "Bypass next download".
- LinkGrabber nested packages, clipboard monitor, gallery pagination (Phase 4); media stream detection, yt-dlp/FFmpeg (Phase 4).
- Capturing `Authorization` by default; LAN/private-network allowlists (`allow_private_network` is never set from the browser); custom URL-scheme hand-off to the desktop app.
- Any change to `dm-core` identity verification (Smart Refresh stays cryptographically verified daemon-side) or to SQLite persistence.
- Telemetry, remote fonts/CDNs, remote code, i18n beyond English.
- Permanently out of scope (unchanged): DRM/CAPTCHA/paywall bypass, TLS-impersonation, DLL injection.

## Capabilities

### New Capabilities
- `native-messaging-host`: Framing, protocol v1, caller verification, daemon adoption, `abort_handoff`, rate limits, boundaries of `dm-native-host`/`ezdl-native-host`.
- `native-host-registration`: Per-browser × per-OS manifests/registry plan, `ezdl native-host` CLI, Desktop integration, portable isolation, stable host copy, sandbox diagnostics.
- `extension-download-capture`: MV3 lifecycle, permission model, classification, method cache, commit-after-confirm, fail-open, bypass controls, popup/badge.
- `credential-handoff-and-consent`: Default-deny cookie/`Authorization` handoff, trusted-host list, host-side sanitization, incognito policy.
- `linkgrabber-and-smart-refresh`: Zero-injection capture, context menus, LinkGrabber v1, 1-Click Smart Refresh.
- `extension-release-and-security-gates`: Extension build/CSP/permission gates R-1..R-14, reproducibility, size budgets, CI/release integration, AMO source bundle, desktop gate updates.

### Modified Capabilities
<!-- None. Daemon header hardening (G-P3-1/2) is additive and specified under `native-messaging-host`; no canonical Phase 1/2 requirement text changes. -->

## Impact

- **Locked ADRs applied/amended:** ADR-001/002 (no `reqwest`/`ring`), ADR-005 (Tauri shell; portable semantics), ADR-009 (workspace shape: **amended to 10 crates** by the ADR-010 addendum). New ADR-010 … ADR-016 (`docs/architecture/03_DEPENDENCY_EVALUATION_AND_ADRS.md`).
- **Target SLOs / budgets verified at Phase 3 exit:** host prototype `<= 1.2 MB` raw; installers `< 20,000,000 B` on all six Tier-1 targets (AppImage `< 120,000,000 B`); host idle RSS `< 6 MB` working set (to be measured; target not yet validated); classification `p95 < 5 ms`; handoff `onCreated -> daemon Running p95 < 400 ms` (local); extension zip `<= 250 KB`; LinkGrabber 5,000 links filter `p95 < 150 ms`; **0** POST/one-time-URL downloads mishandled on the test corpus; fail-open verified for every failure row with SHA-256 equality of the browser's own file.
- **Repository impact (implementation, after Milestone approval — not in Gate 2):** `crates/dm-native-host/`, `apps/extension/`, root `Cargo.toml` (member + `windows-sys` feature), `crates/dm-platform` (registry wrapper), `crates/dm-daemon`/`dm-ipc` (G-P3-1/2), `crates/dm-cli` (`native-host` subcommand), `apps/desktop` (Settings panel, `externalBin`, gate script), `fuzz/` (two targets), `.github/workflows/{ci,release}.yml`, `docs/benchmarks/phase-3-browser-baseline.md`.
- **Skills activated (project scope, `skills-lock.json`):** `extension-create`, `extension-dev`, `extension-manifest`, `extension-analyze`, `extension-test`, `extension-ui` (upstream is Chrome-centric: Firefox/Native Messaging facts come from MDN/Chromium/Edge docs and source).
- **Locked decisions Q1–Q12** are recorded in `design.md` §"Locked Decisions" with the seven mandatory Gate-2 patches (P1–P7).
