# Phase 3 — Browser Integration Baseline (Milestone 3.2)

Measured on Windows 11 x64 (`rustc 1.100.1`, `node v22.17.0`, `openspec 2.4.1`). Unmeasured items are explicitly labelled.

## 1. Native Host Binary & Dependency Boundary (`dm-native-host`)

| Metric | Target | Measured (Verbatim) | Notes |
| :-- | :-- | :-- | :-- |
| `ezdl-native-host.exe` (Windows x64, `--profile dist`, no `dev-extension-ids`) | `<= 2.5 MB` (M3.2 approved) | `1,816,576 B` (`1.82 MB`) | Reduced **`-390,656 B` (`-17.7%`)** from `2,207,232 B` via `[profile.dist.package.dm-native-host] opt-level = "z"` (single audited `dm-ipc` client stack kept per Architect ruling). |
| `ezdl-native-host` (Linux x64 CI, `--profile dist`, no `dev-extension-ids`) | `<= 1.2 MB` (M3.1 stub) / `<= 2.5 MB` (M3.2 full IPC) | `1,987,048 B` (`1.99 MB`) | Verbatim from CI run `50595381586` (`Native Host Boundary & Release Binary Audit`). Compressed installer growth target remains `<= 1 MB` (M3.4). |
| Dev extension ID (`hcmpakifffgclonoljanhkdlilldcknd`) in `dist` binary | Absent | `False` (ASCII byte scan) | Release/dist builds omit `dev-extension-ids`. |
| Banned crates on all 6 Tier-1 targets (`ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `rustls`, `axum`, `hyper-rustls`, `aws-lc-rs`, `tauri`, `wry`, `clap`, `dm-core`, `dm-db`, `dm-net`, `dm-storage`) | `0` | `0` on all 6 targets (`103` crates per target) | `cargo tree --locked -p dm-native-host --target <t> -e normal,build` |
| Root workspace `ring` / `reqwest` on all 6 Tier-1 targets | `0` | `0` / `0` on all 6 targets | `cargo tree --locked --workspace --target <t> -i ring|reqwest` |

## 2. Native Host Runtime SLOs (Windows x64, Portable Temp Root, Debug Build)

Measured against a live portable `ezdl-daemon` spawned by `ezdl-native-host` via `start_daemon` (`ezdl-native-host.json` without BOM, `.portable` marker, `20/20` `enqueue` requests accepted with `start_paused: true`, spaced `65 ms` apart to stay under the `20/s` token bucket):

| Metric | Target | Measured (Verbatim) | Notes |
| :-- | :-- | :-- | :-- |
| Idle `WorkingSet64` (debug build, after `hello`) | `< 6 MB` | `7.82 MB` (`PrivateMemorySize64`: `1.25 MB`) | Debug build; includes shared Windows system DLL mappings. Re-measure on stripped `dist` build (with dev ID or via Firefox/Chrome in M3.4). |
| Active `WorkingSet64` (debug build, after 20 `enqueue`s) | — | `11.53 MB` (`PrivateMemorySize64`: `1.43 MB`) | Live `start_daemon` + IPC connection + 20 round-trips. |
| Local `enqueue` round-trip `p50` | — | `4.86 ms` | `20/20` accepted against real `ezdl-daemon`. |
| Local `enqueue` round-trip `p95` | `< 50 ms` | `5.56 ms` | Max `22.03 ms`. Full sample list: `4.18, 4.3, 4.51, 4.55, 4.62, 4.66, 4.68, 4.71, 4.72, 4.82, 4.86, 4.89, 4.96, 5.05, 5.11, 5.13, 5.45, 5.49, 5.56, 22.03` ms. |

## 3. Real Bugs Caught & Fixed During M3.2 Verification

1. **Cross-origin credential & `Referer` leak in `dm-daemon` (`CVE-2026-64684` + G-P3-2):** `orchestrator.rs` previously passed the original `eph.headers` (including `Cookie`, `Authorization`, custom secret headers) and full untrimmed `detail.referrer_url` directly to `probe.final_url` when opening segment workers and single-stream fallbacks after the probe followed a cross-origin redirect. Fixed via `dm_net::sanitize_for_final_url(&original_url, &final_url, referrer_url, &headers)` (fails closed on parse error). Verified in `crates/dm-daemon/tests/m32_browser_flows.rs`.
2. **Portable-root `--portable` mismatch in `dm-native-host` (`session.rs`):** `LocalDaemonApi::start_daemon` previously passed `self.dirs.root_dir` (`<portable_root>/data`) instead of `portable_root` from `AppMode::Portable(p)`, causing spawned daemons to create `<portable_root>/data/data/run/`. Fixed and verified by real-process `crates/dm-native-host/tests/daemon_integration.rs`.
3. **Note (pre-existing, outside M3.2 diff):** `crates/dm-daemon/src/main.rs` line 57–60 passes `exe_dir` instead of `exe_path` to `dm_platform::resolve_app_dirs` (which calls `.parent()` internally). Flagged for a 1-line fix when portable direct-launch is tested in M3.4.

## 4. Spikes & Items Not Measured on This Host

- **Spike S1 (Firefox MV3 event-page keep-alive with open native port):** `NOT MEASURED ON THIS HOST (deferred to M3.4 CI Firefox runner)` — Firefox is not installed on this Windows host.
- **Spike S2 (Windows Firefox console window flash for console-subsystem host):** `NOT MEASURED ON THIS HOST (deferred to M3.4 CI Firefox runner)` — Firefox is not installed on this Windows host.
- **Local `cargo-fuzz` 5-minute runs (`fuzz_native_frame`, `fuzz_native_sanitize`):** `NOT RUN ON THIS HOST` — neither `cargo-fuzz` nor a `nightly` toolchain is installed locally (`stable-x86_64-pc-windows-msvc` only). Compilation is verified by the CI `fuzz-compile` job.

## 5. Milestone 3.3 — Empirical Spikes `S3`–`S6` (Local Edge 159 & Brave 159)

Tested on **Microsoft Edge `159.0.4402.55`** and **Brave `159.1.101.67`** against a local HTTP origin (`127.0.0.1:0`). Branded **Google Chrome `159.0.8154.110`** disables `--load-extension` in release builds (service worker never launches via CLI flag); Chrome manual testing runs in M3.4 once HKCU/developer registration is active.

### S3 — Download Trigger `webRequest` `type` & Method-Cache Corpus

| Trigger | Observed `type` (Edge 159 / Brave 159) | `method` | `tainted` | `byExtensionId` | Safe Outcome |
| :-- | :-- | :-- | :-- | :-- | :-- |
| `<a href>` attachment | `main_frame` / `main_frame` | `GET` | `false` | `null` | Eligible GET |
| `<a download>` | `other` / `other` | `GET` | `false` | `null` | Eligible GET |
| `window.open` | `main_frame` / `main_frame` | `GET` | `false` | `null` | Eligible GET |
| `location.assign` | `main_frame` / `main_frame` | `GET` | `false` | `null` | Eligible GET |
| Form `POST` attachment | `main_frame` / `main_frame` | `POST` | `true` | `null` | **Blocked (left to browser)** |
| Iframe-targeted `POST` | `sub_frame` / `sub_frame` | `POST` | `true` | `null` | **Blocked (left to browser)** |
| PRG `303` after `POST` (`/prg-start -> /prg-dest.bin`) | `main_frame` (same `requestId`) | `POST -> GET` | **`true`** | `null` | **Blocked via chain taint** |
| One-time token URL (`/once?tok=t1`) | `main_frame` / `main_frame` | `GET` | `false` | `null` | Protected by commit-after-confirm (`410` -> fail-open) |
| `blob:` from `fetch().then(blob)` | *(not emitted as http/https)* | — | — | — | **Blocked by Rule 4 (scheme)** |
| Extension `downloads.download()` | *(not in cache)* | — | *(miss)* | **`null`** | **Blocked by Rule 7 (no GET proof)** |

> **Key empirical finding:** On both Edge 159 and Brave 159, `byExtensionId` was `null` in `onCreated` for extension-initiated `downloads.download()`. Rule 7's positive-GET cache requirement prevented interception independently.

### S4 (`pause -> resume`), S5 (`webRequest` Overhead), S6 (`optional_permissions`)

| Spike | Edge 159 | Brave 159 | Verdict |
| :-- | :-- | :-- | :-- |
| **S4** `Accept-Ranges: bytes` | `s1CanResume=false` -> pause -> `s2CanResume=true` -> resume -> `shaMatch=true` | `s1CanResume=false` -> pause -> `s2CanResume=true` -> resume -> `shaMatch=true` | PASS (initial `canResume` is `false`, so `handoff.ts` safely skips pause unless `item.canResume === true`) |
| **S4** `Accept-Ranges: none` | `s1CanResume=false` -> pause -> `s2CanResume=true` -> resume -> `shaMatch=true` | `s1CanResume=false` -> pause -> `s2CanResume=true` -> resume -> `shaMatch=true` | PASS |
| **S5** `webRequest` handler latency | `p50=0 ms`, `p95=0.1 ms`, `max=0.1 ms` (`12` events) | `p50=0 ms`, `p95=0.1 ms`, `max=0.1 ms` (`14` events) | PASS (`<< 2 ms` target) |
| **S6** `permissions.request` in gesture | Interactive permission dialog opened | Interactive permission dialog opened | PASS (matches ADR-013 Q3 opt-in) |

## 6. Milestone 3.3 — Extension Bundles, Unit/E2E Gates & SLOs

| Metric | Target | Measured (Verbatim) | Notes |
| :-- | :-- | :-- | :-- |
| `dist-chrome.zip` | `<= 250 KB` | `35,409 B` (`35.41 kB`) | `7×` under budget; zero `key` (R-13) |
| `dist-firefox.zip` | `<= 250 KB` | `35,483 B` (`35.48 kB`) | `7×` under budget; MV3 + `gecko_android: 142.0` |
| Popup JS gzip (`chrome-mv3`) | `<= 40 KB` | `20,774 B` (`20.77 kB`) | Nearly `2×` under budget |
| `svelte-check` / `eslint` | 0 errors | 0 errors, 0 warnings | — |
| Vitest (`core`, `popup`, `security`, `parity`) | All pass | **4/4 files, 99/99 passed** | Covers all 9 `classify` rules, §6.6 fail-open rows, `R-1..R-14`, `98/98` token parity |
| `web-ext lint` (Firefox MV3) | 0 errors | 0 errors, 0 notices, 1 warning | Approved Svelte runtime `UNSAFE_VAR_ASSIGNMENT` warning |
| Playwright E2E (`e2e/m33-e2e.mjs`) | 0 POST/once mishandled | **Edge 159 & Brave 159 PASS** | `hits=1`, `shaOk=true` for all 5 cases; `pageErrors=0`; `optionalPermsDefault={wr:false,ck:false}` |
| `onCreated -> daemon Running` latency | `< 400 ms` | `NOT MEASURED (deferred to M3.4)` | Requires browser Native Messaging host registration (`ezdl native-host install` lands in M3.4) |
| `60 s` idle native-port & worker termination | 0 open ports | `NOT MEASURED (deferred to M3.4)` | `NativePortClient` disconnects after `20 s` idle (unit-tested with fake timers); live browser verification in M3.4 |

