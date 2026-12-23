# 08 — Testing Strategy, Reproducible Benchmarks & CI/CD Pipeline

**Status:** Stage 0C Approved (Locked)  
**Project:** `Downdeck` (`downdeck` / `downdeck-daemon`)  
**Tooling Baseline:** `cargo test`, `proptest 1.12.0`, `cargo-fuzz`, `cargo-deny`, `cargo-audit`, `cargo-mutants` (evaluated Phase 1+), GitHub Actions (`actions/attest` SLSA Build Provenance)

---

## 1. Five-Tier Verification & Testing Pyramid

All automated tests run **100% deterministically against local in-process mocks**—zero reliance on flaky public internet URLs in CI.

### Tier 1 — Fast Pure Unit Tests (`dm-core`, `dm-db`, `dm-platform`)
- **State Machine & Scheduler (`dm-core`):** Simulated monotonic clock testing every state transition, AIMD `+10%` throughput-delta scale-up, saturation hold, `429`/`503`/`403` multiplicative backoff + `Retry-After` clamping, `4 s` cooldown hysteresis, `1 MiB`-aligned dynamic in-half splitting, tail-chunk hedging trigger & duplicate discard, and `NormalSegmented` / `Sequential` / `HeadTailPreview` (`2%/2%` `moov` zones) assignment.
- **Security & Parsing Helpers:** Filename sanitizer (Windows reserved names `CON..LPT9`, BiDi `U+202E`, NTFS colons `:` / `::$DATA`, trailing dots/spaces, `> 200`-byte UTF-8 clamping), template variable isolation, FTS5 query sanitizer (hyphens, colons, unbalanced quotes, `NOT`/`NEAR` keywords), `Redacted<T>` log scrubbing, MOTW `Zone.Identifier` URL query/userinfo stripping.

### Tier 2 — Local Mock-Server & IPC Integration Suite (`dm-net`, `dm-storage`, `dm-ipc`, `dm-daemon`)
- **HTTP/1.1, HTTP/2 & HTTP/3 Matrix:** Local `hyper` H1.1/H2 server and `quinn` + `h3 0.0.9` H3 server (using an ephemeral test CA injected strictly under `#[cfg(test)]`).
- **H3 Happy Eyeballs & Circuit Breaker:** Local mock dropping UDP/443 verifies `250 ms` fallback to H2/H1.1 and verifies subsequent requests skip H3 during the `30 min` circuit-breaker TTL.
- **Proxies & SSRF:** Local HTTP `CONNECT` proxy and local `fast-socks5` server on `127.0.0.1` verify:
  1. Direct SSRF to `127.0.0.1` / `169.254.169.254` / `[::ffff:127.0.0.1]` is blocked (`SSRF_BLOCKED`).
  2. Proxy-mode connects to `127.0.0.1` proxy cleanly for public targets while blocking literal private/loopback/metadata/`*.localhost` target URLs and redirects.
  3. Multi-origin `301/302/307/308` redirects strip `Authorization`, `Cookie`, `Proxy-Authorization`, `X-Api-Key`, and custom sensitive headers on every origin change (`CVE-2026-64684`) and reject `https -> http` downgrades.
- **Resume & 1-Click Smart Refresh:** `ETag`/`If-Range` mismatch triggers `RemoteFileChanged`; `--restart` (`restart_from_zero: true`) recovers cleanly; Smart Refresh verifies `ETag` match, CDN Block-0 BLAKE3 match, `< 64 KiB` clean byte-0 restart, and rejects swapped files with `409 REFRESH_IDENTITY_MISMATCH`.
- **IPC Concurrency & Security:** Unix `0700`/`0600` UDS permissions test; Windows Named Pipe SDDL ACL test + **50-concurrent-client connection burst** verifying zero `ERROR_PIPE_BUSY` failures; missing/wrong bearer token `401` test; WebSocket lag recovery test.

### Tier 3 — Property-Based Invariants (`proptest 1.12.0`)
1. **`blake3::hazmat` Merkle Equivalence (Mandatory per ADR-008):**
   - For arbitrary byte vectors across exact edge sizes (`0`, `1`, `1023`, `1024`, `1025`, `1 MiB - 1`, `1 MiB`, `1 MiB + 1`, `2 MiB`, `3 MiB + 137`, random up to `12 MiB`) written in **arbitrary out-of-order block sequences**, assert `dm_storage::merkle::fold_chaining_values(len, block_cvs) == blake3::hash(&input)`.
2. **Byte-Exact Out-of-Order Reassembly:**
   - Across arbitrary split schedules, chunk sizes (`1 B..2 MiB`), and hedged duplicate writes, assert finalized file bytes match source fixture bit-for-bit.
3. **Segment Partition & Lease Invariant:**
   - At every step of random split/complete/pause/resume sequences, assert segments form a strictly non-overlapping partition of `[0, total_len)` with `start <= verified_cursor <= cursor <= end` and `verified_cursor` aligned to `1 MiB` (or `total_len`).
4. **Path Confinement & FTS5 Syntax Safety:**
   - Arbitrary Unicode strings fed to `resolve_safe_dest` never escape `dest_dir` and never contain `:`, NUL, `..`, BiDi overrides, or Windows reserved stems; arbitrary strings fed to `sanitize_fts5_query` **never** return a SQLite FTS5 syntax error.

### Tier 4 — Fault-Injection & Crash-Recovery Harness
- **Network Chaos:** Simulated mid-stream TCP RSTs, `429 Retry-After` storms, truncated bodies (`actual < Content-Length`), and slow-tail stragglers (`10 KB/s` on final chunk triggering tail hedge).
- **Disk & OS Chaos:** Simulated `ENOSPC` disk-full (clean `Failed(InsufficientDiskSpace)` with `.ddpart` preserved for retry), simulated Windows `ERROR_SHARING_VIOLATION` locks during finalize rename (verifying backoff retry succeeds), and symlink-at-destination TOCTOU test (verifying non-clobbering rename writes `name (1).ext`).
- **`SIGKILL` / `TerminateProcess` Crash-Loop Test (`W1–W6`):** Repeatedly spawns `downdeck-daemon`, starts multi-segment downloads, injects hard process kills at randomized offsets (including mid-write, post-flush, and during `Finalizing`), restarts daemon, resumes to 100%, and asserts:
  - Bit-exact SHA-256 & BLAKE3 match against reference fixture (`0` silent corruptions).
  - Uncheckpointed re-downloaded delta per crash stays within the `<= 8–16 MiB` SLO.
- **External `.ddpart` Corruption Test:** Flips random bytes in paused `.ddpart` and verifies `dirty` / block-hash check catches and repairs or flags corruption cleanly.

### Tier 5 — Continuous Fuzzing (`cargo-fuzz`, Nightly Rust)
Fuzz targets maintained in `fuzz/fuzz_targets/` (compiled on every PR via `cargo fuzz build`; executed on scheduled weekly/nightly CI runs):
- **Phase 1 Targets:** `fuzz_url_redirect_parser`, `fuzz_content_disposition`, `fuzz_content_range_retry_after`, `fuzz_filename_template_sanitizer`, `fuzz_fts5_query_sanitizer`, `fuzz_ipc_json_payloads`.
- **Phase 4–5 Targets:** `fuzz_archive_member_paths` (including NTFS ADS `:Zone.Identifier:$DATA` vectors), `fuzz_metalink_xml`, `fuzz_torrent_bencode`.
- **Phase 7 (`M7.1`) Targets:** `fuzz_hls_segment_plan` and `fuzz_mp4_fmp4_demux`, with dictionaries, committed seeds (`fuzz/seeds/`) and a `512 MiB` memory limit (all targets are run by `fuzz-nightly.yml`). The same bodies replay the seeds and `proptest` mutations of them on stable Rust in `stream_fuzz_replay.rs`.
- **Phase 7 (`M7.3`) Target:** `fuzz_curl_parser`, with a dictionary and seeds in the forms that Chromium and Firefox copy; replayed on stable Rust in `curl_fuzz_replay.rs`. `20` targets in all.

**Native streams (`M7.1`):** the `web-e2e` job saves AES-128 TS and fMP4 HLS fixtures through a daemon started with an empty `PATH` and decodes the results in headless Chromium (`apps/web/e2e/streams.mjs`). `ffmpeg` is installed there only to make the fixtures. The same job measures assembly speed and memory for two hours of media and fetch throughput against a plain download, in release.

**Sidecars and extension (`M7.2`):** Deno and `yt-dlp` installs, updates and rollbacks run against a local release server (`m72_sidecars.rs`), and `m72_ytdlp_start.rs` checks the exact arguments, the private temporary folder and a planted `deno`. `apps/extension/e2e/m72-e2e.mjs` drives the badge and the picker in Chromium and asserts that the extension sends no request to the site; `firefox-e2e.mjs` covers the stream requests with the real native host and daemon. The download from a real site (`S7.9`) is a manual check, not a CI job.

**Limits, diagnostics and metered connections (`M7.3`):** `crates/dm-daemon/tests/m73` runs a daemon against a server whose faults each test chooses: the shared limit is measured, every cause of `GET /v1/downloads/{id}/diagnostics` is produced once, and the connection cost is simulated. The cost of the diagnostics is measured in release by the `web-e2e` job. The test matrix prints what each real operating system answers about metered connections, and `check-metered-boundary.sh` keeps that code inside the daemon.

---

## 2. Reproducible Performance Benchmark Methodology (`benches/`)

> **Strict Anti-Hallucination Rule:** No projected or invented benchmark numbers are claimed in architecture docs. All comparative metrics will be generated empirically by the reproducible harness below and committed with hardware/OS metadata.

### Controlled Benchmark Matrix
Comparators: **`downdeck`**, **`aria2`** (`-x 8 -s 8`), **Chrome** (standard browser download), and **IDM** (Windows baseline).

| Benchmark ID | Workload & Network Emulation | Measured Metrics | SLO Target to Pass |
| :--- | :--- | :--- | :--- |
| **`BENCH-01`** | **1 Gbps+ Loopback / LAN Saturation:** `1 GiB` and `10 GiB` local HTTP/2 & HTTP/1.1 mock server | Throughput (MB/s), CPU %, Peak RSS, write syscall count | `>= 125 MB/s`, write buffer `<= 16 MiB` |
| **`BENCH-02`** | **Per-Connection Throttled Server:** Mock enforces `2 MB/s` cap *per TCP stream* (16 MB/s total capacity) | Ramp-up time to steady state, steady throughput, 429 error count (`0`) | Adapts cleanly to saturate `>= 90%` of cap |
| **`BENCH-03`** | **High-Latency Lossy Link:** `150 ms` RTT + `1.5%` packet loss (`tc netem` Linux / router shaper) | H3 vs H2 vs parallel H1.1 completion time | H3 / adaptive parallel beats single-stream baseline |
| **`BENCH-04`** | **99% -> 100% Finalization Latency:** `10 GiB` file on NTFS, APFS, and ext4 | Wall-clock latency from last byte received to `Completed` + BLAKE3 ready | **`< 50 ms`** (`O(1)` rename + `< 1 ms` `blake3::hazmat` fold) |
| **`BENCH-05`** | **HDD vs SSD Coalescing:** `2 GiB` 8-segment download to spinning HDD & NVMe SSD | Disk IOPS, average write request size (`strace`/ETW), throughput | Average write flush `>= 256 KiB`–`1 MiB` |
| **`BENCH-06`** | **Permanent History FTS5 Scale:** Synthetic `50,000`-row and `100,000`-row SQLite DB | Query latency (`p50`, `p95`, `p99`) across prefix, multi-term, and special-char filenames | **`< 50 ms` p95** |
| **`BENCH-07`** | **Idle & Active Memory Profiling:** OS RSS measurement across all 3 Tier-1 OSes | Daemon idle RSS, Tray-minimized combined RSS, Active 50k-row UI combined RSS | Daemon `< 25 MB`, Tray `< 40 MB`, Active `< 180 MB` |

---

## 3. Production GitHub Actions CI/CD Architecture

**Core Principle:** Strictly separate **PR Validation** (untrusted fork-safe, `contents: read` only, zero signing secrets) from **Tag-Triggered Releases** (signed tags `v*.*.*`, isolated release environment, SLSA provenance). All third-party GitHub Actions are pinned to immutable 40-character commit SHAs.

### 3.1 PR & Branch Validation Workflow (`.github/workflows/ci.yml`)
Triggered on `pull_request` and `push` to `main`. Top-level `permissions: { contents: read }`.

| Job | Runner(s) | Exact Required Checks |
| :--- | :--- | :--- |
| **`lint-and-fmt`** | `ubuntu-latest` | `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings` |
| **`msrv-check`** | `ubuntu-latest` | Rust **`1.95.0`** (`cargo check --workspace --all-targets --locked`) |
| **`boundary-audit`** | `ubuntu-latest` | `cargo tree -i ring` (asserts exit failure / zero `ring` crate in tree); asserts `dm-core` has zero `hyper`/`rusqlite`/`axum`/`windows-sys` deps and `dm-cli` has zero `rusqlite`/`axum` server deps |
| **`security-supply-chain`** | `ubuntu-latest` | `EmbarkStudios/cargo-deny-action` (`check advisories licenses bans sources`); `cargo audit --deny warnings`; *(Phases 2–3: `npm audit --audit-level=high` + Tauri CSP/capability lint)* |
| **`test-matrix`** | `ubuntu-latest` (`x64`), `ubuntu-24.04-arm` (`arm64`), `macos-15` (`arm64`), **`macos-15-intel`** (`x64`; `macos-13` retired Dec 2025), `windows-latest` (`x64`, MSVC + NASM), `windows-11-arm` (`arm64`, MSVC + VS **`clang-cl`** for `aws-lc-rs`) | `cargo test --workspace --locked` (unit + local mock integration + `proptest` + crash/fault tests) |
| **`fuzz-compile`** | `ubuntu-latest` (nightly) | Install prebuilt `cargo-fuzz` via SHA-pinned `taiki-e/install-action` (never compiling `cargo-fuzz` from source on every PR) -> `cargo fuzz build` verifying all fuzz targets compile cleanly |
| **`frontend-ci`** *(Phase 2–3)* | `ubuntu-latest` | `npm ci`, `tsc --noEmit`, ESLint, unit tests, WXT build check |

*(Separate scheduled workflow `.github/workflows/fuzz-nightly.yml` runs timed fuzzing sessions weekly and uploads crash artifacts if discovered.)*

### 3.2 Tag-Triggered Cross-Platform Release Workflow (`.github/workflows/release.yml`)
Triggered strictly on version tags `v*.*.*` pushed by maintainers (protected tag ruleset).

```mermaid
flowchart LR
    TAG["Signed Tag vX.Y.Z"] --> VERIFY["Re-run Full Security & Test Gate (deny, audit, test)"]
    VERIFY --> BUILD["Matrix Release Builds (--locked --release): Win x64/ARM64, macOS ARM64/x64, Linux x64/ARM64"]
    BUILD --> SIGN["Platform Signing & Notarization (Win Authenticode, macOS Developer ID + notarytool)"]
    SIGN --> HASH["Generate SHA256SUMS + Verify Installer Size (< 20 MB SLO)"]
    HASH --> ATTEST["SLSA Build Provenance via actions/attest (id-token: write, attestations: write)"]
    ATTEST --> PUB["Publish GitHub Release Draft -> Verify -> Promote"]
```

- **Least-Privilege Permissions:** `id-token: write` and `attestations: write` are granted **only** to the attestation job; `contents: write` is granted **only** to the final GitHub Release publish job.
- **SLSA Provenance Verification:** Every release binary and installer is attested via GitHub's native `actions/attest` (Sigstore-backed in-toto SLSA Build Provenance) so any user or package manager (Scoop, Winget, Homebrew, AUR) can cryptographically verify builds with `gh attestation verify <artifact> --owner <org>`.
- **Size Budget Gate:** Automated CI step fails the release build if compressed desktop installer size exceeds the `20 MB` SLO (excluding optional sidecars).
