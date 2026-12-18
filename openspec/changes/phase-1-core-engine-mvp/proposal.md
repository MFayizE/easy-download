# Proposal: Phase 1 — Core Engine, Local Daemon & Thin CLI MVP

## Why

`EASY DOWNLOAD` aims to supersede Internet Download Manager (IDM) with a modern, open (`MIT OR Apache-2.0`), cross-platform download engine that eliminates IDM's 99% temp-file rebuild freezes, static-connection WAF bans, silent crash corruption, and Windows-only monolith coupling. Phase 1 delivers the foundational daemon-first Rust core engine (`ezdl-daemon`), OS-secured local IPC, and thin CLI (`ezdl`) with empirical SLO verification before layering Desktop UI (Phase 2), Browser Extensions (Phase 3), Media/LinkGrabber (Phase 4), Multi-Protocol drivers (Phase 5), and Remote/WASM plugins (Phase 6) on top.

## What Changes

- Establish an acyclic 9-crate Rust `edition = "2024"` workspace (MSRV `1.95`, `MIT OR Apache-2.0`) with `deny.toml` (banning `ring` and copyleft core crates) and Tier-1 cross-platform GitHub Actions CI (`ci.yml`).
- Implement `dm-net` (`hyper 1.13+`, `hyper-util`, `hyper-rustls`, `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier`, `fast-socks5 1.0.0`, and isolated `quinn 0.11.12` + `h3 0.0.9` + `h3-quinn 0.0.12` with `250 ms` Happy Eyeballs `H3 -> H2 -> H1.1` circuit breaker), enforcing connect-time + proxy-mode SSRF validation and manual per-hop redirects (`CVE-2026-64684`).
- Implement `dm-core` pure state machine, Adaptive Concurrency Controller (EWMA `+10%` delta, AIMD `429`/`503`/`403` backoff, `1 MiB`-aligned dynamic in-half splitting, tail-chunk hedging, `NormalSegmented` / `Sequential` / `HeadTailPreview` priority classes), Smart Router, `SafeDestPath` filename/template sanitizer, and 1-Click Smart Refresh protocol.
- Implement `dm-storage` reduced-copy bounded write-back buffer (`16 MiB` default, `32 MiB` max), single-owner positioned disk writers, filesystem capability probing (NTFS `FSCTL_SET_SPARSE`, APFS `F_PREALLOCATE`, ext4 `fallocate`, exFAT lazy, FAT32 4 GiB fail-fast), `< 1 ms` `blake3::hazmat` Merkle root folding, CRLF-safe OS MOTW, and OS TOCTOU-safe non-clobbering atomic rename with Windows Defender lock retry.
- Implement `dm-db` (`rusqlite >= 0.44.0`, bundled SQLite `3.55.0` patching `RUSTSEC-2026-0459`) single-writer WAL actor + read pool, sanitized FTS5 permanent history, `W1–W6` crash-recovery reconciliation, and true portable mode.
- Implement `dm-ipc`, `ezdl-daemon`, and `ezdl` CLI over Unix Domain Sockets (`0700`/`0600`) and custom Windows `NamedPipeListener` (`axum::serve::Listener`, current-user SID DACL, RAII `LocalFree`, concurrent pipe rotation) with constant-time 256-bit bearer auth, `/v1/...` HTTP + throttled WebSocket events, fault/crash tests, fuzz targets, and reproducible benchmarks (`BENCH-01`..`BENCH-07`).

**Explicit Non-Goals (Deferred to Phases 2–6):**
- Desktop GUI (Tauri v2 — Phase 2), Browser Extension / `ezdl-native-host` (Phase 3), `yt-dlp`/FFmpeg/LinkGrabber/Auto-Extract (Phase 4), BitTorrent/Metalink/SFTP/S3/HF/DoH/NIC binding implementations (Phase 5—only trait hooks in Phase 1), Remote HTTPS/WSS Web UI & WASM Plugin runtime (Phase 6).
- Strictly out of scope permanently: DRM circumvention, CAPTCHA/paywall bypass, TLS-impersonation forks, OS/browser DLL injection, telemetry.

## Capabilities

### New Capabilities
- `workspace-and-ci`: Acyclic 9-crate Rust workspace boundaries, MSRV `1.95` + Tier-1 OS/ARM64 matrix, `cargo-deny`/`cargo-audit` supply-chain gates, and `ring` ban enforcement.
- `secure-http-transport`: Encapsulated `HttpTransport` supporting HTTP/1.1, HTTP/2, isolated auto-fallback HTTP/3, HTTP CONNECT + SOCKS5h proxies, connect-time & proxy-mode SSRF guards, and manual per-hop redirect sanitization.
- `adaptive-segmentation`: Pure download state machine, EWMA throughput-delta + AIMD concurrency controller, `1 MiB`-aligned dynamic in-half splitting, tail-chunk hedging, range priority classes (`NormalSegmented`, `Sequential`, `HeadTailPreview`), and cryptographic 1-Click Smart Refresh.
- `coalesced-storage-and-integrity`: Bounded `16 MiB` coalescing positioned disk writer, filesystem capability probing, `blake3::hazmat` zero-reread `< 1 ms` root folding, CRLF-safe cross-platform MOTW, and TOCTOU-safe non-clobbering atomic completion rename.
- `sqlite-persistence-and-recovery`: `rusqlite >= 0.44.0` WAL single-writer actor + read pool, deterministic FTS5 sanitized permanent history (`< 50 ms` p95 at 50k+ rows), `W1–W6` crash-consistency reconciliation (`0` silent corruption, `<= 8–16 MiB` rollback), and true portable mode.
- `daemon-ipc-and-cli`: OS-secured local IPC (UDS `0600` & custom Windows `NamedPipeListener` implementing `axum::serve::Listener`), 256-bit bearer token auth, versioned `/v1/...` HTTP + throttled WebSocket API, single-instance daemon lifecycle, and `ezdl` CLI.

### Modified Capabilities
<!-- None — greenfield Phase 1 MVP -->

## Impact

- **Locked ADRs Applied:** ADR-001 through ADR-009 in `docs/architecture/03_DEPENDENCY_EVALUATION_AND_ADRS.md`.
- **Target SLOs Verified by Phase 1 Exit:**
  - `ezdl-daemon` idle RSS `< 25 MB`
  - Loopback/LAN throughput `>= 1 Gbps` (`>= 125 MB/s`) with per-download write buffer `<= 16 MiB`
  - `10 GiB` 100% completion latency `< 50 ms` (`O(1)` rename + `< 1 ms` `blake3::hazmat` fold)
  - `SIGKILL` crash-loop integrity: `0` silent byte corruptions, `<= 8–16 MiB` uncheckpointed rollback
  - `50,000`-row FTS5 search latency `< 50 ms` p95
- **New Files (Upon Approval & Apply):** `Cargo.toml`, `deny.toml`, `crates/dm-{protocol,platform,core,net,storage,db,ipc,daemon,cli}/`, `benches/`, `fuzz/`, `.github/workflows/ci.yml`.
