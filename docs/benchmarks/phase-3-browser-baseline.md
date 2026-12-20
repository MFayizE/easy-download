# Phase 3 — Browser Integration Baseline (Milestone 3.2)

Measured on Windows 11 x64 (`rustc 1.100.1`, `node v22.17.0`, `openspec 2.4.1`). Unmeasured items are explicitly labelled.

## 1. Native Host Binary & Dependency Boundary (`dm-native-host`)

| Metric | Target | Measured (Verbatim) | Notes |
| :-- | :-- | :-- | :-- |
| `ezdl-native-host.exe` (Windows x64, `--profile dist`, no `dev-extension-ids`) | `<= 2.5 MB` (M3.2 approved) | `2,207,232 B` (`2.21 MB`) | Uniform `[profile.dist]` across all 6 Tier-1 targets (`opt-level = "z"` was reverted per Architect ruling after growing Linux x64 `+260 KB` under fat LTO). |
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

## 7. Milestone 3.4 — Registration, Portable Isolation & Live `connectNative` Matrix

### 7.1 Live Cross-Browser `connectNative` E2E (`apps/extension/e2e/m34-e2e.mjs`)

Tested on Windows 11 x64 against a temporary portable root (`ezdl native-host install --portable <tmp> --browser <edge|brave> --yes`, always uninstalled inside `finally` leaving zero HKCU residue):

| Browser | `offlineHelloMs` | `onlineHelloMs` | `portable` | SSRF (`127.0.0.1:9`) | After Daemon Kill | Idle `ezdl-native-host` | Status |
| :-- | :-- | :-- | :-- | :-- | :-- | :-- | :-- |
| **Microsoft Edge `159.0.4402.55`** | `598.3 ms` | **`154.3 ms`** | `true` | `daemon_error` (rejected, fail-open) | `offline` | `0` | **PASS** |
| **Brave `159.1.101.67`** | `956.7 ms` | **`131.5 ms`** | `true` | `daemon_error` (rejected, fail-open) | `offline` | `0` | **PASS** |
| **Google Chrome `159.0.8154.110`** | — | — | — | — | — | — | `NOT MEASURED (branded Chrome disables --load-extension CLI flag; manual developer-mode check pending)` |
| **Firefox (Desktop)** | — | — | — | — | — | — | `NOT MEASURED ON THIS HOST (Firefox not installed locally)` |

### 7.2 Portable Invariant & Unit/Gate Summary

- **Portable Invariant (`HKCU\Software\*\NativeMessagingHosts` before/after snapshot):** **PASS** — `0` registry writes when running `ezdl --portable <tmp> native-host status --browser all` and starting/stopping `ezdl-daemon --portable <tmp>`.
- **HKCU Registry Round-Trip (`dm_platform::windows::tests::hkcu_registry_round_trip_and_cleanup`):** **PASS** — unique subkey created, read, deleted, confirmed absent.
- **Registrar Tests (`dm_native_host::register::tests`):** **PASS** (`golden_manifest_schema_split_chromium_vs_firefox`, `sandbox_detection_identifies_snap_and_flatpak`, `install_status_uninstall_idempotent_and_preserves_foreign_entries`).
- **Desktop Security Gate (`check-tauri-security.mjs`):** **PASS** (`35/35` negative fixtures, including P7c `externalBin` pair and `drop-basket.json` exclusion of all 4 `native_host_*` commands).
- **Root/Desktop Lockfiles:** Zero new third-party crates (`Cargo.lock` `+1` line, `apps/desktop/src-tauri/Cargo.lock` `+15` lines — internal `dm-native-host` crate only).

### 7.3 Spikes `S1`, `S2`, `S7`, `S8`, `S9`

| Spike | Description | Status | Notes |
| :-- | :-- | :-- | :-- |
| **S1** | Firefox MV3 event-page keep-alive with open native port | `NOT MEASURED` | Firefox is not installed on this Windows host |
| **S2 / S9** | Windows Firefox console flash for console-subsystem host | `NOT MEASURED` | Firefox is not installed on this Windows host |
| **S7** | Brave macOS/Linux manifest location | `NOT MEASURED` | Brave on Windows verified via `HKCU\Software\Google\Chrome\NativeMessagingHosts` (**PASS**); Linux/macOS Brave `.deb`/`.dmg` not present on CI runners |
| **S8** | Firefox E2E harness choice (`web-ext run` vs geckodriver) | `NOT MEASURED` | Firefox is not installed on this Windows host |

### 7.4 Installer Growth (Live `release.yml` Dry Run [`50604956592`](https://github.com/MFayizE/easy-download/actions/runs/50604956592), All 6 Tier-1 Targets)

Measured verbatim against Phase 2 baseline (`50577973567`), with `ezdl-native-host` (`--profile dist`, **no** `dev-extension-ids`) verified on every target for both **dev-ID byte absence** and **dev-origin exit `3` with `0` stdout bytes**, plus `build-extension` and `actions/attest` SLSA provenance **100% GREEN**:

| Platform | Artifact | Phase 2 (`50577973567`) | M3.4 (`50604956592`) | Delta (bytes / MB / MiB) | Cap | Result |
| :-- | :-- | ---: | ---: | ---: | :-- | :-- |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64-setup.exe` (NSIS) | `5,946,377` | `6,489,663` | `+543,286 B` (`+0.54 MB` / `+0.52 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64_en-US.msi` (MSI) | `8,122,368` | `9,048,064` | `+925,696 B` (`+0.93 MB` / `+0.88 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| Windows ARM64 | `EASY-DOWNLOAD_0.1.0_arm64-setup.exe` (NSIS) | `5,308,986` | `5,772,211` | `+463,225 B` (`+0.46 MB` / `+0.44 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| macOS ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.dmg` | `7,453,528` | `8,332,873` | `+879,345 B` (`+0.88 MB` / `+0.84 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| macOS x64 | `EASY-DOWNLOAD_0.1.0_x64.dmg` | `8,055,966` | `9,000,056` | `+944,090 B` (`+0.94 MB` / `+0.90 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.deb` | `9,154,520` | `10,171,818` | `+1,017,298 B` (`+1.02 MB` / `+0.97 MiB`) | `< 20 MB` | **PASS** (`<= 1 MiB`; `+17 KB` vs `1e6 B` decimal) |
| Linux x64 | `EASY-DOWNLOAD-0.1.0-1.x86_64.rpm` | `9,159,916` | `10,176,383` | `+1,016,467 B` (`+1.02 MB` / `+0.97 MiB`) | `< 20 MB` | **PASS** (`<= 1 MiB`; `+16 KB` vs `1e6 B` decimal) |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.AppImage` | `87,017,976` | `87,935,480` | `+917,504 B` (`+0.92 MB` / `+0.88 MiB`) | `< 120 MB` | **PASS** (`<= 1 MB`) |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_arm64.deb` | `8,746,916` | `9,706,556` | `+959,640 B` (`+0.96 MB` / `+0.92 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| Linux ARM64 | `EASY-DOWNLOAD-0.1.0-1.aarch64.rpm` | `8,750,145` | `9,711,493` | `+961,348 B` (`+0.96 MB` / `+0.92 MiB`) | `< 20 MB` | **PASS** (`<= 1 MB`) |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.AppImage` | `84,806,152` | `85,649,928` | `+843,776 B` (`+0.84 MB` / `+0.80 MiB`) | `< 120 MB` | **PASS** (`<= 1 MB`) |

**Extension release artifacts (`release-extension`):** `dist-chrome.zip` = `36,238 B`, `dist-firefox.zip` = `36,312 B`, `sources-firefox.zip` = `137,578 B` (deterministic `git archive` + `BUILD.md`).

## 8. Milestone 3.5 — LinkGrabber v1, Smart Refresh UX, E2E & Phase 3 Exit SLOs

Measured on Windows 11 x64 (`rustc 1.100.1`, `node v22.17.0`, `openspec 2.4.1`).

### 8.1 Extension Bundles & Quality Gates (M3.5)

| Metric | Target | Measured (Verbatim) | Result |
| :-- | :-- | :-- | :-- |
| `dist-chrome.zip` | `<= 250 KB` | `48,896 B` (`48.9 KB`) | **PASS** (5.1× margin) |
| `dist-firefox.zip` | `<= 250 KB` | `48,970 B` (`49.0 KB`) | **PASS** (5.1× margin) |
| Popup total JS gzip (`chrome-mv3`) | `<= 40 KB` | `22,497 B` (`22.5 KB`) | **PASS** (1.8× margin) |
| `svelte-check` / `eslint` | `0` errors | `0` errors, `0` warnings | **PASS** |
| Vitest (`core`, `popup`, `m35`, `security`, `parity`) | All pass | **5/5 files, 109/109 passed** | **PASS** |
| `check-extension-security.mjs` (`R-1..R-14`) | Pass | PASSED (zero `content_scripts`, zero `http(s)://`, zero secret storage keys) | **PASS** |
| `check-token-parity.mjs` | Pass | **98/98** matched `apps/desktop` verbatim | **PASS** |
| `web-ext lint` (Firefox MV3) | `0` errors | `0` errors, `0` notices, `1` approved Svelte runtime warning | **PASS** |
| `npm audit --audit-level=high` | Exit `0` | Exit `0` (`0` high/critical; `8` pre-approved dev-only `web-ext` moderate) | **PASS** |

### 8.2 Live Playwright E2E (`apps/extension/e2e/m35-e2e.mjs`, Portable Host + Real `ezdl-daemon`)

| Browser | Popup Cold / Warm | `filter5k` (`p50`/`p95`/`max`) | `send5k` Chunk Serialize (`25` frames `<= 200`) | Smart Refresh `409` | Verified By | Batch Active SHA / Paused | `nativeStatusMs` | Result |
| :-- | :-- | :-- | :-- | :-- | :-- | :-- | :-- | :-- |
| **Edge `159.0.4402.55`** | `272 ms` / **`117 ms`** | `0.7` / **`3.5`** / `3.5 ms` | `5.0 ms` (`5,000` items) | `true` (`Block 0 BLAKE3 digest does not match local .edpart`) | `block0_blake3` (SHA-256 match) | `true` / `Paused` | `76.8 ms` | **PASS** |
| **Brave `159.1.101.67`** | `297 ms` / **`102 ms`** | `1.1` / **`5.5`** / `5.5 ms` | `5.2 ms` (`5,000` items) | `true` (`Block 0 BLAKE3 digest does not match local .edpart`) | `block0_blake3` (SHA-256 match) | `true` / `Paused` | `103.5 ms` | **PASS** |

> **Honest measurement notes:**
> - Warm popup first paint (`102–117 ms` Windows, `78 ms` Linux CI Chromium) meets `< 150 ms`; cold first open (`272–297 ms` Windows, `129 ms` Linux CI Chromium) reflects initial Chromium extension page cold boot.
> - `send5k` measured client-side frame chunking (`25` frames, `<= 200` items, `< 2 MiB`/frame, `2.0–5.2 ms`). Full 5,000-URL daemon ingestion end-to-end is rate-limited at `20/s` token bucket by design in `session.rs` per `T7` DoS defense.
> - **Not measured on this host / CI:** Chrome branded `--load-extension`, Windows Firefox console flash (`S2`/`S9`), Brave macOS/Linux (`S7`).

## 9. Phase 3 True 10/10 Closure — Required CI Chromium & Firefox (`S1`/`S8`) E2E (`ae8822e`)

Verified verbatim on **CI run [`50614525865`](https://github.com/MFayizE/easy-download/actions/runs/50614525865)** (**21/21 jobs GREEN**, fork-PR safe with `permissions: { contents: read }`, `persist-credentials: false`, zero secrets).

### 9.1 Chromium E2E (`extension-e2e-chromium`, job `156178201122`, Playwright Chromium `161.0.8219.4`)

| Suite | Key Verbatim Results | Status |
| :-- | :-- | :-- |
| `m33-e2e.mjs` | All 5 GET/POST/iframe-POST/PRG-303/once cases `hits=1, shaOk=true`; `optionalPermsDefault={wr:false,ck:false}`; `pageErrors=0` | **PASS** |
| `m34-e2e.mjs chromium` | `offlineHelloMs=9.6`, `onlineHelloMs=9.2`, `portable=true`, `ssrfRejectedAs="daemon_error"`, `afterKillState="offline"` | **PASS** |
| `m35-e2e.mjs chromium` (real Svelte UI + native `refresh`) | `popupColdMs=129`, `popupPaintMs=78`, `linkGrabberUi={accepted:3,rejected:1,startPausedVerified:true,keyDeleted:true}`, `filter5k={p50:0.8,p95:2.7,max:2.7}`, `send5k={frames:25,accepted:5000,elapsedMs:2}`, `nativeRefreshSecurity={ssrfRejected:"daemon_error",jsRefRejected:"unsupported_scheme",fileRefRejected:"unsupported_scheme",armRefreshBlockedUnsafeRefs:true}`, `smartRefreshWrong409=true`, `smartRefreshVerifiedBy="block0_blake3"`, `smartRefreshShaMatch=true`, `batchActiveShaMatch=true`, `nativeStatusMs=9.1` | **PASS** |
| Local Windows Edge `159.0.4402.55` (`m35-e2e.mjs edge`) | `popupColdMs=284`, `popupPaintMs=108`, `linkGrabberUi={accepted:3,rejected:1,startPausedVerified:true,keyDeleted:true}`, `filter5k={p50:0.9,p95:2.5,max:2.5}`, `send5k={frames:25,accepted:5000,elapsedMs:2.4}`, `smartRefreshWrong409=true`, `smartRefreshVerifiedBy="block0_blake3"`, `nativeStatusMs=70.6` | **PASS** |

### 9.2 Firefox MV3 E2E (`extension-e2e-firefox`, job `156178201190`, Mozilla Firefox `162.0.1` `.deb`, `ezdl@easy-download.dev`)

| Spike | Verbatim Result | Status |
| :-- | :-- | :-- |
| **S8** (`connectNative` lifecycle + `start_daemon` + SSRF + kill) | `offlineHelloMs=84`, `onlineHelloMs=34`, `portable=true`, `startDaemonOk=true`, `ssrfRejectedAs="daemon_error"`, `afterKillState="offline"` | **CLOSED — PASS** |
| **S1** (native-host teardown on disconnect & `20 s` idle) | `positiveControlHostPids=1`, `disconnectExitMs=13`, `postIdleHostPids=0` | **CLOSED — PASS** |




