# Phase 3 — Browser Integration Baseline (Milestone 3.2)

Measured on Windows 11 x64 (`rustc 1.100.1`, `node v22.17.0`, `openspec 2.4.1`). Unmeasured items are explicitly labelled.

## 1. Native Host Binary & Dependency Boundary (`dm-native-host`)

| Metric | Target | Measured (Verbatim) | Notes |
| :-- | :-- | :-- | :-- |
| `ezdl-native-host.exe` (Windows x64, `--profile dist`, no `dev-extension-ids`) | `<= 1.2 MB` (M3.1 stub) / `<= 2.5 MB` (M3.2 full IPC) | `2,207,232 B` (`2.21 MB`) | Grew `+1.22 MB` from M3.1 stub (`987,136 B`) upon linking `dm-ipc` (`client`), `hyper`, `hyper-util`, `tokio-tungstenite`, `url`, and `tokio` (`net`/`io-util`/`time`/`sync`). `[profile.dist]` inherits `release` (`opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`). Flagged for Architect review before M3.4 (options: per-package `opt-level = "z"` or lightweight HTTP/WS IPC client). |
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
