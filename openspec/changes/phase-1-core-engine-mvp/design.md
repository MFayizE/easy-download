# Design: Phase 1 — Core Engine, Local Daemon & Thin CLI MVP

## Context

This design translates the locked Phase 0 Tier-1 architecture (`docs/architecture/01..09`, ADRs 001–009 ACCEPTED) into an executable Phase 1 Rust workspace. `EASY DOWNLOAD` (`ezdl` CLI + `ezdl-daemon`) operates across Tier-1 platforms (Windows 10/11 x64/ARM64, macOS 13+ Apple Silicon/Intel, Linux x64/ARM64) under `MIT OR Apache-2.0`, Rust `edition = "2024"`, MSRV `1.95`.

## Goals / Non-Goals

**Goals:**
- Deliver an acyclic 9-crate workspace where `dm-core` is 100% pure/I/O-free and `dm-cli` has zero SQLite or server dependencies (ADR-009).
- Saturate `>= 1 Gbps` links via adaptive concurrency (`1..8` default, `16` max) without triggering WAF bans or wasting sockets on HTTP/2 CDNs (ADR-007).
- Eliminate IDM's 99% rebuild freeze and full-file re-read using bounded `16 MiB` coalesced positioned writes, `blake3::hazmat` `1 MiB` subtree chaining-value folding (`< 1 ms`), CRLF-safe OS MOTW, and OS non-clobbering atomic rename (ADR-008).
- Prove zero silent corruption across `W1–W6` power-loss/crash windows via `sync_data()`-before-SQLite-WAL ordering and `1 MiB`-aligned durable cursors (ADR-003, `05_DATA_PERSISTENCE_AND_HISTORY.md`).
- Expose versioned `/v1/...` HTTP + WebSocket IPC exclusively over OS-ACL-isolated UDS / custom Windows `NamedPipeListener` + constant-time bearer auth (ADR-004).
- Leave clean Phase 2–6 trait boundaries (`ProtocolDriver`, `DnsResolver`, `StorageBackend`, `SmartRouter`, `PostProcessor`, `PluginHost`) ready without speculative overbuilding.

**Non-Goals:**
- Desktop WebView UI (Phase 2), browser extension / Native Messaging shim (Phase 3), `yt-dlp`/FFmpeg/LinkGrabber/auto-extract (Phase 4), BitTorrent/Metalink/SFTP/S3/HF/DoH runtime drivers (Phase 5), remote HTTPS/WSS listener & WASM runtime (Phase 6).

## Decisions

### 1. Workspace & Crate Boundaries (ADR-009)
- `crates/dm-protocol`: Zero-I/O wire DTOs (`/v1/...`), `DownloadEvent`, `ErrorEnvelope`, `Redacted<T>`.
- `crates/dm-platform`: Isolated OS FFI (`windows-sys 0.101.0`, Unix `libc`/std `FileExt`): positioned writes, FS capability probing (`GetVolumeInformationW`/`statfs`), sparse/pre-alloc (`FSCTL_SET_SPARSE` — **never** `SetFileValidData`), MOTW (`:Zone.Identifier` CRLF-safe, macOS `0081;<ts_hex>;EASY DOWNLOAD;`, Linux `user.xdg.origin.url`), UDS/Windows Named Pipe SID DACL + RAII `LocalFree`, non-clobbering rename (`MoveFileExW(0)` / `renameat2(RENAME_NOREPLACE)` / `renamex_np(RENAME_EXCL)`), portable path resolution, single-instance lockfile, Phase 5 NIC binding stub.
- `crates/dm-core`: Pure state machine, AIMD/throughput-delta concurrency controller, `1 MiB` block-aligned dynamic splitter, tail hedger, priority scheduler (`NormalSegmented`/`Sequential`/`HeadTailPreview`), `SafeDestPath` sanitizer (`str::floor_char_boundary`), Smart Router, Smart Refresh state machine, core trait definitions.
- `crates/dm-net`: `SecureConnector` (`hyper 1.13+`, `hyper-util 0.1.21+`, `hyper-rustls = { version = "0.27.10", default-features = false, features = ["aws-lc-rs", "http1", "http2", "rustls-platform-verifier", "tls12", "logging"] }` — note `http2` and `rustls-platform-verifier` are OFF by default!, `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier 0.7.1`, `socket2 >= 0.6.3`, `fast-socks5 1.0.0`), manual per-hop redirect engine, isolated `QuinnH3Driver` (`quinn = { version = "0.11.12", default-features = false, features = ["runtime-tokio", "rustls-aws-lc-rs", "platform-verifier", "bloom"] }`, `h3 0.0.9`, `h3-quinn 0.0.12`, `250 ms` Happy Eyeballs + 30-min circuit breaker).
- `crates/dm-storage`: Byte-budgeted semaphore (`16 MiB` default / `64 KiB` permits), per-segment write coalescer (`512 KiB–1 MiB`), single-owner download disk writer thread, `dm_storage::merkle` (`blake3 = "1.8.9"` — `blake3::hazmat` is compiled unconditionally with no `hazmat` Cargo feature! Exact tree-folding algorithm: for `total_len <= 1 MiB` [0 or 1 block] finalize directly via standard `blake3::Hasher::finalize()`, never calling `merge_subtrees_root` on a single child; for `total_len > 1 MiB` ($M \ge 2$ blocks) compute each `1 MiB` block's and final partial tail block's `ChainingValue` via `HasherExt::set_input_offset(block_index * 1_048_576)` + `finalize_non_root()`, then fold `cv_0..cv_{M-1}` using BLAKE3's power-of-two binary stack reducer calling `merge_subtrees_non_root` on equal-sized left pairs and folding the remaining stack right-to-left with `merge_subtrees_root` on the final top pair), optional `sha2` linear pass, finalize orchestration with Windows Defender `ERROR_SHARING_VIOLATION` backoff retry.
- `crates/dm-db`: `rusqlite >= 0.44.0` (`bundled`, SQLite `3.55.0`), WAL `synchronous=NORMAL` (opt-in `FULL`), `cache_size=-4000`, `mmap_size=0`, single-writer actor (`BEGIN IMMEDIATE`, `8 MiB`/`2 s` batched checkpoints), `2–4` connection read pool, `sanitize_fts5_query`, `W1–W6` startup reconciler, permanent history + *Relocated/Missing* status.
- `crates/dm-ipc`: Feature-gated `server` (`axum 0.8.9`, Unix `UnixListener` + custom Windows `NamedPipeListener` with concurrent pipe-instance rotation & transient backoff) and `client` (`hyper` + `tokio-tungstenite 0.30.0` over UDS / Named Pipe, zero `reqwest`).
- `crates/dm-daemon` (`ezdl-daemon`): Composition root wiring all adapters, download queue orchestrator, graceful `5 s` drain shutdown, single-instance lockfile, 256-bit CSPRNG bearer token file.
- `crates/dm-cli` (`ezdl`): Thin `clap 4.6+` client depending strictly on `dm-protocol`, `dm-ipc(client)`, and `dm-platform(paths)` with auto-daemon spawn, `--portable`, `--json`, `--watch`, stdin `-` URL piping.

### 2. Core Invariants
- **Block-Aligned Checkpoints:** `verified_cursor` advances **strictly** on completed `1 MiB` (`2^10` BLAKE3 chunks) boundaries (plus final EOF partial block), maintaining a 1:1 invariant with `download_block_hashes(download_id, block_index, blake3_cv)`.
- **Causal Durability Barrier (Mandatory Pre-Rename `computed_blake3` for `W5`):** `write(.edpart) -> sync_data(.edpart) -> SQLite BEGIN IMMEDIATE (segments + blake3_cv) -> Verifying->Finalizing SQLite BEGIN IMMEDIATE (mandatorily persisting computed_blake3 BEFORE rename!) -> Finalize (sync_data -> MOTW -> non-clobber rename -> Unix dir fsync) -> SQLite Completed`.
- **Zero Plaintext Auth Persistence:** Ephemeral headers/cookies stay in `Redacted<T>` memory structures only, scrubbed on completion/cancel and stripped from logs and MOTW URLs.

## Risks / Trade-offs

- **`h3 0.0.9` Pre-1.0 Maturity:** Isolated inside `dm-net::h3_driver` behind `HttpTransport` with `250 ms` Happy Eyeballs fallback and 30-min host circuit breaker so UDP/H3 failures never degrade H2/H1.1 reliability.
- **`fast-socks5 1.0.0` Transitive Duplicates:** Pulls `socket2 0.5.10` and `thiserror 1.0.69`; explicitly allowlisted in `deny.toml` per Stage 0C decision `OQ-04`.
- **Windows ARM64 `aws-lc-rs` Build Requirement:** CI and docs explicitly configure Visual Studio C++ Clang Compiler (`clang-cl`) alongside MSVC Build Tools on `windows-11-arm`.
- **`blake3::hazmat` Sharp Edge:** Confined exclusively to `dm_storage::merkle` and gated by exhaustive `proptest` equivalence tests against `blake3::hash()` across edge file sizes (`0`, `1`, `1024`, `1 MiB - 1`, `1 MiB`, `1 MiB + 1`, multi-MiB + tail).
