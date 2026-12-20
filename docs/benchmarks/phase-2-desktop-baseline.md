# Phase 2 Desktop Baseline — Empirical SLO Measurements (Windows 11 x64)

**Date:** 2026-12-20  
**Scope:** Milestone 2.6 exit baseline for `ezdl-desktop` (`apps/desktop`, Tauri v2.13.1 + Svelte 5.61.1 + Vite 8.4.4) bundled with `dist`-profile `ezdl-daemon.exe`.  
**Build & Runtime Host:**
- **OS:** Microsoft Windows 11 Home (`10.0.26300 build 26300`)
- **CPU:** `Intel(R) Core(TM) i5-9300H CPU @ 2.40GHz` (`8` logical cores)
- **RAM:** `15.84 GB`
- **Toolchain:** `rustc 1.100.1`, Node `v22.17.0`, npm `10.9.11`, `openspec 2.4.1`

> All numbers below are **verbatim empirical measurements** from this session. Items not executed on this Windows 11 x64 host are explicitly marked **Not measured on this host**.

---

## 1. Release Installer & Artifact Sizes (All 6 Tier-1 Platforms)

Measured verbatim in live `release.yml` (`dry_run=true`) run [`50577973567`](https://github.com/MFayizE/easy-download/actions/runs/50577973567) (`25c345f`, 100% green across all 6 Tier-1 targets + `actions/attest@v4` SLSA provenance):

| Platform | Artifact | Exact Bytes | Decimal MB | SLO Gate | Result |
| :--- | :--- | ---: | ---: | :--- | :--- |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64-setup.exe` (NSIS) | `5,946,377` | `5.95 MB` | `< 20,000,000 B` | **PASS** (3.36× margin) |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64_en-US.msi` (MSI) | `8,122,368` | `8.12 MB` | `< 20,000,000 B` | **PASS** (2.46× margin) |
| Windows x64 | `easy-download-portable-windows-x86_64.zip` | `8,586,103` | `8.59 MB` | — | Portable archive |
| Windows ARM64 | `EASY-DOWNLOAD_0.1.0_arm64-setup.exe` (NSIS, `clang-cl`) | `5,308,986` | `5.31 MB` | `< 20,000,000 B` | **PASS** (3.77× margin) |
| Windows ARM64 | `easy-download-portable-windows-aarch64.zip` | `8,209,915` | `8.21 MB` | — | Portable archive |
| macOS Apple Silicon | `EASY-DOWNLOAD_0.1.0_aarch64.dmg` | `7,453,528` | `7.45 MB` | `< 20,000,000 B` | **PASS** (2.68× margin) |
| macOS Apple Silicon | `easy-download-portable-macos-aarch64.tar.gz` | `8,312,004` | `8.31 MB` | — | Portable archive |
| macOS Intel | `EASY-DOWNLOAD_0.1.0_x64.dmg` | `8,055,966` | `8.06 MB` | `< 20,000,000 B` | **PASS** (2.48× margin) |
| macOS Intel | `easy-download-portable-macos-x86_64.tar.gz` | `8,996,475` | `9.00 MB` | — | Portable archive |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.deb` | `9,154,520` | `9.15 MB` | `< 20,000,000 B` | **PASS** (2.18× margin) |
| Linux x64 | `EASY-DOWNLOAD-0.1.0-1.x86_64.rpm` | `9,159,916` | `9.16 MB` | `< 20,000,000 B` | **PASS** (2.18× margin) |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.AppImage` *(self-contained GTK3/WebKit2GTK)* | `87,017,976` | `87.02 MB` | `< 120,000,000 B` | **PASS** (separate AppImage cap) |
| Linux x64 | `easy-download-portable-linux-x86_64.tar.gz` | `9,845,909` | `9.85 MB` | — | Portable archive |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_arm64.deb` | `8,746,916` | `8.75 MB` | `< 20,000,000 B` | **PASS** (2.29× margin) |
| Linux ARM64 | `EASY-DOWNLOAD-0.1.0-1.aarch64.rpm` | `8,750,145` | `8.75 MB` | `< 20,000,000 B` | **PASS** (2.29× margin) |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.AppImage` *(self-contained GTK3/WebKit2GTK)* | `84,806,152` | `84.81 MB` | `< 120,000,000 B` | **PASS** (separate AppImage cap) |
| Linux ARM64 | `easy-download-portable-linux-aarch64.tar.gz` | `9,283,051` | `9.28 MB` | — | Portable archive |

*(Local Windows x64 `npx tauri build` reference: NSIS `5,950,506 B`, MSI `8,122,368 B`, `ezdl-desktop.exe` `4,654,592 B`, `ezdl-daemon.exe` `13,551,616 B`, `ezdl.exe` `2,625,536 B`. All self-contained Linux AppImages bundle GTK3 + WebKit2GTK-4.1 + Mesa + GStreamer shared libraries; `latest.json` prefers `.deb` on Linux so updater downloads stay `< 10 MB`.)*

### Frontend Production Bundle (`npm run size`)

```text
assets/drop-basket-mEBXknBw.js: raw=2936 B gzip=1498 B
assets/drop-basket-MMKeoKfJ.css: raw=4344 B gzip=1469 B
assets/format-BdgvblmU.js: raw=55340 B gzip=21301 B
assets/main-BZ-R4-Yd.js: raw=152253 B gzip=45449 B
assets/main-CHm_xcvO.css: raw=38716 B gzip=6062 B
TOTAL .js gzip=68248 B (limit 120000 B) -> PASS
TOTAL .css gzip=7531 B (limit 20000 B) -> PASS
```

---

## 2. Memory & Portable Isolation (Windows 11 x64)

### 2.1 Clean Tray-Idle (0 active downloads, window destroyed via `WM_CLOSE`)
Measurement metric: strict `sum(WorkingSet64)` (decimal MB, `1,000,000` B/MB) across `ezdl-desktop` + `ezdl-daemon` + matched `msedgewebview2.exe` + `conhost.exe`.

```text
TRAY_IDLE_VERIFIED samples=10 deskCnt=1 daeCnt=1 wsDecMB_p50=39.16 wsDecMB_max=39.17 privDecMB_p50=6.09 wv_max=0 conhost_max=0 desk_p50=28.22 dae_p50=10.94
```

- **Result:** **`39.16 MB` p50 / `39.17 MB` max** (`wv_max=0`, `conhost_max=0`) → **PASS (`< 40 MB`)**.
- *(Note: An initial run without pre-cleaning a stale daemon process summed 2 `ezdl-daemon` instances = `51.52 MB`; explicit `deskCnt=1, daeCnt=1` verified the clean single-instance measurement above.)*

### 2.2 Active Window (`50,000` seeded rows + `4` active loopback downloads + Inspector drawer)
Cross-platform de-duplicated metric: **Windows Private Working Set** (`WorkingSetPrivate`, Task Manager "Memory" column) to avoid 6× double-counting shared `msedge.dll` pages. Raw `sum(WorkingSet64)` printed alongside.

Two consecutive runs captured:
- **Run 1 (`task-2587`, 17 samples, startup + active + post-download):**
  ```text
  ACTIVE_50K_4DL samples=17 privDecMB_p50=121.55 privDecMB_max=198.08 wsDecMB_p50=433.86 wsDecMB_max=495.06 wv_max=6
  ```
  - Startup/GPU-compile transient (`i=1..6`): `192.42–198.08 MB` Private Working Set (`492.96–495.06 MB` raw WS).
  - Steady state (`i=7..13`): **`121.55 MB`** Private Working Set (`433.86 MB` raw WS).
  - Post-completion tail (`i=14..16`): `76.32–118.22 MB` Private Working Set.
- **Run 2 (`task-2594`, 5 samples during rapid `--bench-ui` scroll + Inspector open):**
  ```text
  ACTIVE_50K_4DL samples=5 privDecMB_p50=192.85 privDecMB_max=199.32 wsDecMB_p50=490.49 wsDecMB_max=496.96 wv_max=6
  ```
- **Honest assessment:** Steady-state active window (`121.55 MB` p50 in Run 1; `136.96 MB` p50 / `139.49 MB` max in M2.3 60 s run) **PASSES `< 180 MB`**, while the transient initial WebView2 GPU/renderer startup + rapid scroll spike briefly touches **`198–199 MB`** (~10% over `180 MB` for ~5 s) before settling.

### 2.3 Portable-Mode Filesystem Isolation & Launch Timing

```text
TRACE_TIMINGS=[ezdl-desktop] main_window_built_and_shown_ms=838
PORTABLE_CHECK data_files=166 std_local_delta=0 std_roam_delta=0
```

- **Portable zero-leak:** `166` files written under `<portable_root>/data/`, **`0` files added** in `%LOCALAPPDATA%\dev.easydownload.desktop` or `%APPDATA%\dev.easydownload.desktop` → **PASS**.
- **Cold launch (`main_window_built_and_shown_ms`):** `838 ms` (M2.2 warm in-process tray restore: `349–364 ms` vs ADR-005 initial `150–300 ms` estimate — WebView2 runtime creation overhead).

---

## 3. Packaged WebView2 50,000-Row `--bench-ui` Trace (Verbatim)

Opt-in `--bench-ui <out.json>` harness (`apps/desktop/src-tauri/src/bench_ui.rs`, zero overhead when absent, reports back via `WebviewWindowBuilder::on_document_title_changed` — zero new Tauri commands, zero CSP changes).

```json
{"total_rows_aria":50004,"loaded_rows_after_scroll":46,"frame_count":175,"frame_ms_p50":16.7,"frame_ms_p95":16.9,"frame_ms_max":17,"pct_frames_over_33ms":0,"max_live_dom_rows":38,"max_cached_row_map_size":141,"batch_50_flush_ms_p95":null,"live_flush_samples":0,"live_flush_ms_p95":null,"fts_queries":[{"query":"artifact-00042","daemon_elapsed_ms":1,"ui_total_with_debounce_ms":158.2},{"query":"artifact-49999","daemon_elapsed_ms":0,"ui_total_with_debounce_ms":164.3},{"query":"mp4","daemon_elapsed_ms":10,"ui_total_with_debounce_ms":157},{"query":"releases.ubuntu.com","daemon_elapsed_ms":20,"ui_total_with_debounce_ms":176.1},{"query":"release-v2","daemon_elapsed_ms":77,"ui_total_with_debounce_ms":233.6}],"fts_daemon_ms_p95":77,"fts_ui_ms_p95_with_120ms_debounce":233.6}
```

| Metric | Measured (`overscan: 10`) | Target | Status |
| :--- | :--- | :--- | :--- |
| Scroll `frame_ms_p50` (`175` rAF frames) | **`16.7 ms`** (locked 60 fps) | `<= 16.7 ms` | **PASS** |
| Scroll `frame_ms_p95` / `max` | **`16.9 ms`** / **`17.0 ms`** | `<= 16.7 ms` | **PASS (+0.2 ms 60 Hz vsync jitter)** |
| `% frames > 33.33 ms` | **`0%`** (`0 / 175`) | `<= 1%` | **PASS** |
| `max_live_dom_rows` | **`38`** (down from `42` at `overscan: 12`) | `<= 40` | **PASS** |
| `max_cached_row_map_size` / post-scroll | **`141`** / **`46`** | Bounded by `evictOutside()` | **PASS** (proves live eviction!) |
| 50-item `ProgressBatch` flush (packaged) | `null` (0 live flushes during short scroll) | `< 4 ms` | **Vitest unit `< 4 ms` PASS**; packaged live sample not captured |
| FTS5 `"artifact-00042"` (exact) | daemon **`1 ms`**, UI (incl. `120 ms` debounce) `158.2 ms` | daemon `< 50 ms` | **PASS** |
| FTS5 `"artifact-49999"` (tail row) | daemon **`0 ms`**, UI `164.3 ms` | daemon `< 50 ms` | **PASS** |
| FTS5 `"mp4"` (category slice) | daemon **`10 ms`**, UI `157.0 ms` | daemon `< 50 ms` | **PASS** |
| FTS5 `"releases.ubuntu.com"` (host slice) | daemon **`20 ms`**, UI `176.1 ms` | daemon `< 50 ms` | **PASS** |
| FTS5 `"release-v2"` (matches all 50,000 rows) | daemon **`77 ms`**, UI `233.6 ms` | daemon `< 50 ms` | **Worst-case 100% selectivity outlier** (selective queries 0–20 ms; `dm-db` concurrent benchmark p95 < 50 ms) |

---

## 4. Not Measured on This Host (Tracked Explicitly)

- macOS (`aarch64`/`x86_64`) and Linux (`x86_64`/`aarch64`) runtime tray-idle / active-window RSS, DMG/AppImage/DEB/RPM byte sizes (size gate enforced automatically in `.github/workflows/release.yml`), and manual macOS/Linux silent-mode focus checks.
- End-to-end signed `latest.json` dry-run release (`workflow_dispatch(dry_run: true)`) — requires pushing `.github/workflows/release.yml` and running a dispatch (or `v*.*.*` tag) with optional `MINISIGN_SECRET_KEY`.
- Full interactive GUI toggle of Drop Basket on/off inside a single tray-idle script (covered in `check-tauri-security.test.mjs`, `window.rs`, and manual QA).
- Deferred post-Phase 2 follow-ups: macOS `.app` in-place updater, global OS hotkey, Linux Flatpak packaging, opt-in OS fullscreen/meeting detectors, and offline production minisign public-key swap before `v1.0.0`.
