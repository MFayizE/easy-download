# Phase 4 Empirical Baseline — Media Streams, Safe Auto-Extraction & Post-Download Automation

- **Commit (`M4.5` implementation & E2E):** `64f248750e38cba1123ea3cd53e73e55317766f2` (`feat(m4.5)` `1b02ca7` + `m45-e2e.mjs` fixes `51ef6d0`, `64f2487`)
- **CI Run (`ci.yml`):** [`50632741425`](https://github.com/MFayizE/easy-download/actions/runs/50632741425) — **`21/21` GREEN**
- **Live 6-Target Release Dry-Run (`release.yml`, `dry_run=true`):** [`50633274041`](https://github.com/MFayizE/easy-download/actions/runs/50633274041) — **All 6 Tier-1 builds + Extension Zips + `SHA256SUMS` + `latest.json` + Sigstore SLSA Provenance GREEN**
  - Rekor transparency log: `https://search.sigstore.dev?logIndex=4512140983`
  - GitHub attestation: `https://github.com/MFayizE/easy-download/attestations/84204167`

> Unmeasured local host items are explicitly labelled rather than estimated.

---

## 1. Live 6-Target Desktop Installer Sizes & Phase 3 Delta (`release.yml` [`50633274041`](https://github.com/MFayizE/easy-download/actions/runs/50633274041))

| Platform | Artifact | Phase 3 (`50604956592`) | Phase 4 (`50633274041`) | Delta | Cap | Result |
| :--- | :--- | ---: | ---: | ---: | ---: | :--- |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64-setup.exe` (NSIS) | `6,489,663 B` | `7,172,558 B` (`7.17 MB`) | `+682,895 B` (`+0.68 MB`) | `< 20 MB` | **PASS** |
| Windows x64 | `EASY-DOWNLOAD_0.1.0_x64_en-US.msi` (MSI) | `9,048,064 B` | `9,969,664 B` (`9.97 MB`) | `+921,600 B` (`+0.92 MB`) | `< 20 MB` | **PASS** |
| Windows x64 | `easy-download-portable-windows-x86_64.zip` | — | `10,446,575 B` (`10.45 MB`) | — | — | **OK** |
| Windows ARM64 | `EASY-DOWNLOAD_0.1.0_arm64-setup.exe` (NSIS) | `5,772,211 B` | `6,362,962 B` (`6.36 MB`) | `+590,751 B` (`+0.59 MB`) | `< 20 MB` | **PASS** |
| Windows ARM64 | `easy-download-portable-windows-aarch64.zip` | — | `9,950,331 B` (`9.95 MB`) | — | — | **OK** |
| macOS ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.dmg` | `8,332,873 B` | `9,051,173 B` (`9.05 MB`) | `+718,300 B` (`+0.72 MB`) | `< 20 MB` | **PASS** |
| macOS ARM64 | `easy-download-portable-macos-aarch64.tar.gz` | — | `9,974,780 B` (`9.97 MB`) | — | — | **OK** |
| macOS x64 | `EASY-DOWNLOAD_0.1.0_x64.dmg` | `9,000,056 B` | `9,792,183 B` (`9.79 MB`) | `+792,127 B` (`+0.79 MB`) | `< 20 MB` | **PASS** |
| macOS x64 | `easy-download-portable-macos-x86_64.tar.gz` | — | `10,804,217 B` (`10.80 MB`) | — | — | **OK** |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.deb` | `10,171,818 B` | `11,838,290 B` (`11.84 MB`) | `+1,666,472 B` (`+1.67 MB`) | `< 20 MB` | **PASS** |
| Linux x64 | `EASY-DOWNLOAD-0.1.0-1.x86_64.rpm` | `10,176,383 B` | `11,845,832 B` (`11.85 MB`) | `+1,669,449 B` (`+1.67 MB`) | `< 20 MB` | **PASS** |
| Linux x64 | `EASY-DOWNLOAD_0.1.0_amd64.AppImage` | `87,935,480 B` | `89,434,616 B` (`89.43 MB`) | `+1,499,136 B` (`+1.50 MB`) | `< 120 MB` | **PASS** |
| Linux x64 | `easy-download-portable-linux-x86_64.tar.gz` | — | `12,528,939 B` (`12.53 MB`) | — | — | **OK** |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_arm64.deb` | `9,706,556 B` | `11,314,494 B` (`11.31 MB`) | `+1,607,938 B` (`+1.61 MB`) | `< 20 MB` | **PASS** |
| Linux ARM64 | `EASY-DOWNLOAD-0.1.0-1.aarch64.rpm` | `9,711,493 B` | `11,318,962 B` (`11.32 MB`) | `+1,607,469 B` (`+1.61 MB`) | `< 20 MB` | **PASS** |
| Linux ARM64 | `EASY-DOWNLOAD_0.1.0_aarch64.AppImage` | `85,649,928 B` | `87,091,720 B` (`87.09 MB`) | `+1,441,792 B` (`+1.44 MB`) | `< 120 MB` | **PASS** |
| Linux ARM64 | `easy-download-portable-linux-aarch64.tar.gz` | — | `11,812,660 B` (`11.81 MB`) | — | — | **OK** |

- **Bundled GPL/LGPL/UnRAR sidecars:** **`0` matches** for `ffmpeg`, `yt-dlp`, or `unrar` across `.github/workflows/release.yml` and every installer/portable archive.
- **Native host binary (`dist`, no dev IDs):** `2,047,464 B` (`2.05 MB`, limit `<= 2.5 MB`, zero `dm-postproc`/archive/keyring leaks across all 6 Tier-1 targets).

---

## 2. Runtime Memory, Security Timing & Bundle SLOs

| Metric | SLO Target | Measured Value | Notes |
| :--- | :--- | :--- | :--- |
| Headless `ezdl-daemon` idle RAM (Windows x64 `--profile dist`, standalone) | `< 25 MB` `WorkingSet64` | **`9.99 MB` `WorkingSet64`** (`2.42 MB` private) | **PASS** — decimal MB, median & max over 5 samples after 5 s settle (`target/dist/ezdl-daemon.exe`, `15,440,896 B`). Debug binary reference: `14.56 MB` WS / `2.89 MB` priv. |
| Desktop minimized-to-tray combined RAM (Windows x64 `release` + `dist`, `clipboard_monitor: true` parked) | `< 40 MB` `WorkingSetPrivate` *(Option 1 aligned)* | **`5.90 MB` `WorkingSetPrivate`** (`7.46 MB` `PrivateBytes`; `52.13 MB` raw `sum(WorkingSet64)`) | **PASS** — `60/60` 1-Hz samples after 30 s settle, `wv_max = 0`, `conhost_max = 0`, BOM-free `ui-state.json` verified `clipboard_monitor: true`. Breakdown: `ezdl-desktop.exe` `4,935,680 B` (`28.58 MB` WS / `3.68 MB` `WorkingSetPrivate` / `4.66 MB` priv); `ezdl-daemon.exe` `15,440,896 B` (`23.54 MB` WS / `2.22 MB` `WorkingSetPrivate` / `2.81 MB` priv). Raw `+12.60 MB` WS vs M2.6 (`39.16 MB`) is shared read-only image & OS DLL pages; committed `PrivateBytes` grew only `+1.37 MB` vs M2.6 (`6.09 MB`). |
| Zip decompression-bomb abort latency (`M4.1` `archive_security`) | `< 2 s` | **`17 ms`** | Verbatim from `audit_m41_review.txt` |
| `tar.gz` decompression-bomb abort latency (`M4.1` `archive_security`) | `< 2 s` | **`51 ms`** | Verbatim from `audit_m41_review.txt` |
| Process-tree cancel latency (`M4.2` `m42_security`) | `< 1 s` | **`153 ms`** | Verbatim from `audit_m42_review.txt` (Windows Job Object / Unix PGID) |
| Extension `dist-chrome.zip` (`50627628030` / `50632741425`) | `<= 250 KB` | **`53,866 B`** (`53.87 kB`) | Reproducible across clean builds |
| Extension `dist-firefox.zip` (`50627628030` / `50632741425`) | `<= 250 KB` | **`53,940 B`** (`53.94 kB`) | `web-ext lint`: `0` errors, `1` pre-existing Svelte runtime warning |
| Extension popup JS (`popup-*.js`) | `<= 40 KB` gzip | **`15.97 kB` raw** | Passed `R-1..R-14` gzip gate & `98/98` token parity |
| Desktop Frontend JS total gzip (`50632741425`) | `<= 120,000 B` | **`74,582 B`** | **PASS** (`64/64` Vitest, `37/37` security fixtures, `0` npm audit high+) |
| Desktop Frontend CSS total gzip (`50632741425`) | `<= 20,000 B` | **`8,307 B`** | **PASS** |

---

## 3. End-to-End Security & Browser E2E Verification (`M4.5`)

### 3.1 Consolidated Rust Security Exit Suite (`crates/dm-daemon/tests/m45_security_exit.rs`)
- Result (local + all 6 Tier-1 CI targets): **`6 passed; 0 failed`** (`0.51 s` local).
  - `m45_1_archive_security_motw_and_manual_extract_delete_semantics`: `CVE-2026-58052` ADS, zip-slip, symlink, bomb abort (`< 2 s`), MOTW propagation, manual `extract { delete_archive: true }` deletes on 100% success, preserves archive on failure or mismatched `expected_checksum`, and download engine rejects mismatched `expected_checksum` (`LocalFileCorrupted`).
  - `m45_2_tampered_sidecar_and_plaintext_http_refused`: rejects plaintext `http://` sidecar URLs and fails closed (`TamperedBinary`) when an approved binary's bytes change.
  - `m45_3_shell_metacharacter_filename_stays_discrete_argv`: `$(id); echo pwn & calc.mp4` stays discrete `argv` across `yt-dlp`, `FFmpeg`, AV, and user hooks.
  - `m45_4_av_exit_code_verdict_fidelity`: `MpCmdRun` (`0` clean / `2` warning-or-threat) and `clamscan` (`0` clean / `1` threat / `2` error).
  - `m45_5_hash_only_virustotal_zero_upload_and_auto_sha256`: auto-computes `SHA-256` on a BLAKE3-only download and sends `GET /api/v3/files/{sha256}` with `0`-byte body.
  - `m45_6_7_8_zero_secrets_portable_memory_vault_and_ipc_traversal_refusal`: Portable Mode `memory_only == true`, zero secret bytes in SQLite DB/WAL/SHM and captured `tracing` logs, and `dm-ipc` refuses `../`/slash traversal on sidecars, vault kinds, and download IDs.

### 3.2 Live Playwright Chromium E2E (`apps/extension/e2e/m45-e2e.mjs` — CI Job `156235069815`)
Verbatim JSON output from CI run [`50632741425`](https://github.com/MFayizE/easy-download/actions/runs/50632741425):
```json
{"ok":true,"browser":"chromium","duration_ms":1497,"ssrf_inspect_stream_rejected":true,"drm_fairplay_no_cta":true,"drm_widevine_no_cta":true,"drm_send_stream_refused":true,"clean_hls_has_send_cta":true,"nested_packages_modes":["domain","preset","regex"],"pagination_detected_pages":[2,3],"background_fetches":0}
```

### 3.3 Supply-Chain, Fuzz & Boundary Notes
- **`cargo-fuzz` targets:** All `11` targets (including `fuzz_archive_member_paths`, `fuzz_hls_dash_manifest`, and `fuzz_checksum_file`) **compile cleanly** in CI `Fuzz Targets Build Check`. Long-duration local fuzzing campaigns were **not** run on this Windows host (no `nightly`/`cargo-fuzz` installed locally).
- **Tier-1 zero-banned crate hygiene:** `0` matches for `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `zstd-sys`, `liblzma-sys` across all 6 Tier-1 targets; `0` `dm-postproc`/archive/`keyring-core` leaks into `dm-core`, `dm-cli`, `dm-native-host`, or `ezdl-desktop`.
- **Root `cargo audit --deny warnings`:** Zero-ignore pass across `362` crate dependencies (`secret-service 6.0.0` + `zbus 6.8.0`).
