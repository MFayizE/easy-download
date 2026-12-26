# 03 — Dependency Evaluation & Architecture Decision Records (ADRs)

**Status:** ADRs 001–009 **ACCEPTED** (Stage 0A & Stage 0B Locked)  
**Project:** `Downdeck` (`MIT OR Apache-2.0`, Rust `edition = "2024"`, MSRV `1.95`)  
**Verification Date:** December 2026 (verified against crates.io, npm, NVD/RustSec, and upstream docs)

> **Evidence Standard:** Every entry distinguishes **Verified Facts** (from upstream crates.io/docs/advisories), **Assumptions**, and **Recommendations**. Exact patch versions will be locked in `Cargo.lock` when Phase 1 begins; version ranges below represent minimum verified safe baselines.

---

## 1. Candidate Dependency & Technology Evaluations

### 1.1 Async Runtime, Networking, TLS & Proxies

#### `tokio` + `tokio-util`
- **Official Repo:** `https://github.com/tokio-rs/tokio`
- **Docs URL:** `https://docs.rs/tokio` | `https://docs.rs/tokio-util`
- **Verified Versions:** `tokio 1.54.2` (MSRV `1.85`, requires `socket2 ^0.6.3`), `tokio-util 0.7.20`
- **License:** `MIT`
- **Maintenance Status:** Actively maintained industry-standard Rust async runtime.
- **Verified Capabilities:** Multi-threaded work-stealing runtime, async TCP/UDP, native Unix Domain Sockets (`UnixListener`/`UnixStream`), native Windows Named Pipes (`tokio::net::windows::named_pipe`), `CancellationToken` & `TaskTracker` (`tokio-util`), bounded channels (`mpsc`, `broadcast`, `watch`), `spawn_blocking`.
- **Known Limitations:** Blocking file I/O must be offloaded to dedicated disk writer threads to avoid starving async reactor threads.
- **Alternatives:** `smol`, `compio`/`monoio` (thread-per-core `io_uring`, weaker cross-platform ecosystem).
- **Recommendation & Rationale:** **ADOPT (Phase 1).** De facto ecosystem standard; directly interoperates with `hyper`, `quinn`, `hickory-resolver`, `axum`, and `tauri`.

#### `hyper` + `hyper-util` + `hyper-rustls`
- **Official Repos:** `https://github.com/hyperium/hyper` | `https://github.com/hyperium/hyper-util` | `https://github.com/rustls/hyper-rustls`
- **Docs URLs:** `https://docs.rs/hyper` | `https://docs.rs/hyper-util` | `https://docs.rs/hyper-rustls`
- **Verified Versions:** `hyper 1.13.1`, `hyper-util 0.1.21` (`0.1.22` upstream), `hyper-rustls 0.27.10`
- **Licenses:** `hyper` & `hyper-util`: `MIT`; `hyper-rustls`: `Apache-2.0 OR ISC OR MIT`
- **Maintenance Status:** Actively maintained, production-proven HTTP/1.1 & HTTP/2 foundation.
- **Verified Capabilities:** Low-level, deterministic control over connection pools, custom connectors (connect-time IP validation against DNS rebinding/SSRF, `socket2` NIC binding, HTTP `CONNECT` & SOCKS5 proxy wrapping), exact `Range` header control, HTTP/2 stream multiplexing, and manual per-hop redirect orchestration. `hyper-rustls 0.27.10` bridges `hyper 1.x` cleanly to `rustls 0.23` (`aws-lc-rs`); **important feature note:** both `http2` and `rustls-platform-verifier` are **OFF by default** in `hyper-rustls 0.27.10` (defaults enable `http1` and `rustls-native-certs`), so we MUST configure `hyper-rustls = { version = "0.27.10", default-features = false, features = ["aws-lc-rs", "http1", "http2", "rustls-platform-verifier", "tls12", "logging"] }`.
- **Known Limitations:** `hyper-util`'s built-in proxy helper (`client-proxy`) handles HTTP/HTTPS proxies only—**not SOCKS5** (covered by `fast-socks5` below).
- **Alternatives:** `reqwest` (wraps `hyper`), `ureq` (sync HTTP/1.1 only).
- **Recommendation & Rationale:** **ADOPT behind internal `HttpTransport` trait (Phase 1).** Grants full security & socket control and eliminates `CVE-2026-64684`-class automatic redirect header leaks.

#### `reqwest` (Evaluated Alternative)
- **Official Repo / Docs:** `https://github.com/seanmonstar/reqwest` | `https://docs.rs/reqwest`
- **Verified Version:** `0.13.5` | **License:** `MIT OR Apache-2.0`
- **Known Limitations / Advisories:**
  1. `http3` feature is **still unstable** and requires compiling the workspace with `RUSTFLAGS="--cfg reqwest_unstable"`.
  2. Automatic redirect following has repeatedly led to cross-origin header/SSRF bugs (`CVE-2026-64684`, `CVE-2026-95623`).
  3. Less transparent access to connect-time socket options, custom `Alt-Svc` caching, and deterministic local UDS / Named Pipe clients.
- **Recommendation & Rationale:** **DO NOT USE.** Our `dm-net` crate builds cleanly on `hyper` + `hyper-util` + `hyper-rustls` + `quinn`/`h3`, avoiding `--cfg reqwest_unstable` and keeping one audited egress path for downloads and local IPC clients alike.

#### `quinn` + `h3` + `h3-quinn`
- **Official Repos:** `https://github.com/quinn-rs/quinn` | `https://github.com/hyperium/h3`
- **Docs URLs:** `https://docs.rs/quinn` | `https://docs.rs/h3` | `https://docs.rs/h3-quinn`
- **Verified Versions (Exact Compatible Pairing):** `quinn 0.11.12`, **`h3 0.0.9`**, **`h3-quinn 0.0.12`** *(Note: `h3-quinn 0.0.12` pairs with `h3 0.0.9`; using `h3 0.0.8` causes duplicate incompatible `h3` versions in `Cargo.lock`.)*
- **Licenses:** `quinn`: `MIT OR Apache-2.0`; `h3` & `h3-quinn`: `MIT`
- **Maintenance Status:** `quinn` is mature and active; `h3`/`h3-quinn` are active Hyperium crates but pre-1.0 (`0.0.x`).
- **Critical Cargo Feature Requirement:** `quinn 0.11.12` enables `rustls-ring` in its default features! We **MUST** configure:
  ```toml
  quinn = { version = "0.11.12", default-features = false, features = ["runtime-tokio", "rustls-aws-lc-rs", "platform-verifier", "bloom"] }
  ```
  so Cargo never compiles deprecated `ring` alongside `aws-lc-rs`.
- **Known Limitations:** `h3 0.0.9` is pre-1.0; UDP/443 is often blocked by corporate firewalls.
- **Recommendation & Rationale:** **ADOPT isolated behind `HttpTransport` as an opt-in / auto-fallback driver (`H3 -> H2 -> H1.1` with automatic circuit-breaker fallback, Phase 1).**

#### `rustls` + `aws-lc-rs` + `rustls-platform-verifier`
- **Official Repos:** `https://github.com/rustls/rustls` | `https://github.com/aws/aws-lc-rs` | `https://github.com/rustls/rustls-platform-verifier`
- **Docs URLs:** `https://docs.rs/rustls` | `https://docs.rs/aws-lc-rs` | `https://docs.rs/rustls-platform-verifier`
- **Verified Versions:** `rustls 0.23.49` (patched `>= 0.23.46` for `RUSTSEC-2026-0346` & `RUSTSEC-2026-0349`), `aws-lc-rs >= 1.19.0` (`1.20.0` upstream; `aws-lc-sys 0.47+`), `rustls-platform-verifier 0.7.1`
- **Licenses:** `rustls`: `Apache-2.0 OR ISC OR MIT`; `aws-lc-rs`: `Apache-2.0 OR ISC`; `rustls-platform-verifier`: `MIT OR Apache-2.0`
- **Verified Critical Facts:**
  1. **`rustls 0.23.48` officially deprecated `rustls::crypto::ring::default_provider()`** because `ring` lacks post-quantum key exchange (`X25519MLKEM768`). Using `ring` fails `-D warnings` CI builds.
  2. **`aws-lc-rs` Windows Build Prerequisites:**
     - **Windows `x86_64` (non-FIPS):** CMake is no longer required; requires MSVC Build Tools + NASM (or `prebuilt-nasm` feature / `AWS_LC_SYS_PREBUILT_NASM=1`, which applies **only** to `x86_64` non-FIPS).
     - **Windows `aarch64` (Tier-1 ARM64):** `prebuilt-nasm` does **not** apply; requires **Visual Studio C++ Clang Compiler (`clang-cl`)** alongside MSVC Build Tools.
  3. `rustls-platform-verifier 0.7.1` delegates certificate chain validation to native OS trust stores (Windows CryptoAPI, macOS Security.framework, Linux CA bundles), supporting corporate proxies/CAs cleanly without disabling TLS verification.
- **Recommendation & Rationale:** **ADOPT `rustls` (`aws-lc-rs` exclusively, `default-features = false` where needed to exclude `ring`) + `rustls-platform-verifier 0.7.1` (Phase 1).**

#### Phase 1 SOCKS5 Proxy Crate: `fast-socks5` vs `tokio-socks`
- **Candidates:**
  1. **`fast-socks5`** (`https://github.com/dizda/fast-socks5` | `https://docs.rs/fast-socks5`): Latest **`1.0.0`**, **`MIT`**, **`#![forbid(unsafe_code)]`**, supports IPv4/IPv6/Domain (`ATYP`), No-Auth + RFC 1929 Username/Password + Custom Auth, and first-class **TCP `CONNECT` + UDP `ASSOCIATE`**.
  2. **`tokio-socks`** (`https://github.com/sticnarf/tokio-socks` | `https://docs.rs/tokio-socks`): Latest **`0.5.3`**, **`MIT`**, lightweight TCP client (`Socks5Stream::connect_with_password`), slower upstream maintenance (fragmented into forks like `better-socks` for UDP).
- **Recommendation & Rationale:** **ADOPT `fast-socks5 1.0.0` (Phase 1)** inside our custom `HyperConnector` (`dm-net`). It is `1.0` stable, MIT-licensed, 100% safe Rust (`#![forbid(unsafe_code)]`), supports RFC 1929 auth + IPv6 + domain resolution via proxy (preventing DNS leaks when using SOCKS5h!), and includes UDP `ASSOCIATE` for future Phase 5/QUIC needs. **Transitive Dependency Note:** `fast-socks5 1.0.0` transitively pulls `socket2 0.5.10` and `thiserror 1.0.69` alongside our workspace's `socket2 0.6.x` / `thiserror 2.x`; explicitly allowlist these two duplicates in `deny.toml` (or replace later with a ~120-LOC internal RFC 1928/1929 TCP SOCKS5 client in `dm-net` if zero duplicate crate policy is desired).

#### `socket2` & `hickory-resolver`
- **Official Repos:** `https://github.com/rust-lang/socket2` | `https://github.com/hickory-dns/hickory-dns`
- **Docs URLs:** `https://docs.rs/socket2` | `https://docs.rs/hickory-resolver`
- **Verified Versions:** `socket2 >= 0.6.3` (`0.6.7` target; required by `tokio 1.54.1`), `hickory-resolver 0.26.4`
- **Licenses:** Both `MIT OR Apache-2.0`
- **Verified Platform Nuances (NIC Binding):** `socket2`'s `bind_device` (`SO_BINDTODEVICE`) is **Linux-only**. Cross-platform NIC binding in `dm-platform` MUST dispatch by OS:
  - **Linux:** `SO_BINDTODEVICE` (`socket2::Socket::bind_device`)
  - **macOS:** `IP_BOUND_IF` / `IPV6_BOUND_IF` (`socket2::Socket::bind_device_by_index_v4` / `v6`)
  - **Windows:** `IP_UNICAST_IF` / `IPV6_UNICAST_IF` (via `windows-sys`) or binding to the target adapter's local IP address (`Socket::bind`).
- **Recommendation & Rationale:** **ADOPT `socket2` (Phase 1)** for TCP tuning & Phase 5 NIC-binding hook; **DESIGN `DnsResolver` trait (Phase 1)** and plug in **`hickory-resolver` for DoH in Phase 5**.

---

### 1.2 Storage, Persistence, Integrity & Buffers

#### `rusqlite` (Bundled SQLite)
- **Official Repo / Docs:** `https://github.com/rusqlite/rusqlite` | `https://docs.rs/rusqlite`
- **Verified Version:** `0.44.0` (MSRV `1.89.0`; pulls `libsqlite3-sys 0.41.0` bundling **SQLite `3.55.0`**)
- **License:** `MIT` (Bundled SQLite is Public Domain)
- **Security Status:** Fully patched against **`RUSTSEC-2026-0459`** (`CVE-2026-119375`, which affected bundled SQLite `< 3.54.0` in `rusqlite <= 0.40`).
- **Alternatives:** `sqlx` (`0.9.1`, `MIT OR Apache-2.0`) — rejected for Phase 1 due to heavier compile-time/binary footprint and compile-time offline cache friction for a single-writer embedded local DB.
- **Recommendation & Rationale:** **ADOPT `rusqlite >= 0.44.0` (`features = ["bundled"]`) (Phase 1)** behind a dedicated single-writer actor + read-only pool (`dm-db`).

#### `blake3`, `sha2`, `bytes`
- **Official Repos:** `https://github.com/BLAKE3-team/BLAKE3` | `https://github.com/RustCrypto/hashes` | `https://github.com/tokio-rs/bytes`
- **Verified Versions:** `blake3 1.8.9` (`blake3::hazmat` is compiled unconditionally — no `hazmat` Cargo feature), `sha2 0.11.3`, `bytes >= 1.11.1` (`1.12.2` target)
- **Licenses:** `blake3`: `CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception`; `sha2`: `MIT OR Apache-2.0`; `bytes`: `MIT`
- **Recommendation & Rationale:** **ADOPT all three (Phase 1)** for rolling per-block integrity (`blake3`), standard external checksum verification (`sha2`), and ref-counted coalesced write buffers (`bytes`).

---

### 1.3 Daemon IPC, Windows OS Primitives, CLI & Testing

#### `axum` + `tokio-tungstenite` + `windows-sys` (vs `interprocess` / `tonic`)
- **Official Repos & Verified Versions:**
  - **`axum`**: `https://github.com/tokio-rs/axum` | `0.8.9` | `MIT`
  - **`tokio-tungstenite`**: `https://github.com/snapview/tokio-tungstenite` | `0.29.0` | `MIT` (client-side WebSocket over UDS / Named Pipe for `dm-cli` & Tauri Rust bridge; aligned with `axum 0.8.9`'s internal `^0.29.0`)
  - **`windows-sys`**: `https://github.com/microsoft/windows-rs` | `0.101.0` | `MIT OR Apache-2.0` (thin, zero-overhead Win32 FFI for Named Pipe SDDL/DACL security attributes, `IP_UNICAST_IF`, sparse/pre-alloc ioctls, `GetVolumeInformationW`)
  - **`interprocess`** *(evaluated)*: `https://github.com/kotauskas/interprocess` | `2.4.10`–`2.4.11` | `MIT OR Apache-2.0`
  - **`tonic`** *(evaluated)*: `https://github.com/hyperium/tonic` | `0.14.11` | `MIT` (rejected for local IPC: `protoc` tooling overhead, larger binary, lacks native browser Web UI compatibility)
- **Recommendation & Rationale:** **ADOPT native Tokio UDS (Unix) + custom Windows `NamedPipeListener` (`tokio::net::windows::named_pipe::ServerOptions` + `windows-sys` SID DACL) implementing `axum::serve::Listener`, serving `axum 0.8.9` HTTP + WebSocket API (Phase 1).** Why native Tokio + `windows-sys` over `interprocess`? Implementing `axum::serve::Listener` directly over Tokio's `UnixListener` and `NamedPipeServer` gives explicit control over Windows `SECURITY_ATTRIBUTES` (current-user SID DACL), concurrent pipe-instance pre-creation (preventing `ERROR_PIPE_BUSY`), and zero wrapper indirection.

#### `clap`, `tracing`, `proptest`
- **Verified Versions & Licenses:** `clap 4.6.10` (`MIT OR Apache-2.0`), `tracing 0.1.44`–`0.1.45` (`MIT`), `proptest 1.12.0` (`MIT OR Apache-2.0`).
- **Recommendation & Rationale:** **ADOPT all three (Phase 1).**

---

### 1.4 Desktop UI & Future-Phase Candidates (Phases 2–6 Boundary Verification)

| Component | Phase | Official Repo / Docs | Verified Version | License | Verdict & Key Notes |
| :--- | :---: | :--- | :--- | :--- | :--- |
| **`tauri`** | P2 | `github.com/tauri-apps/tauri` / `v2.tauri.app` | `2.13.1` (MSRV `1.92`) | `Apache-2.0 OR MIT` | **ADOPT.** Thin client to `dm-daemon`; `window.destroy()` tray mode; `AppDirectoriesOverride` portable mode (macOS WKWebView `data_directory` caveat documented in ADR-005). |
| **`slint`** | P2 | `github.com/slint-ui/slint` / `docs.slint.dev` | `1.19.1` | `GPLv3` / Royalty-Free / Commercial | **REJECT.** Incompatible with permissive `MIT OR Apache-2.0` core without copyleft or attribution restrictions. |
| **`gpui`** | P2 | `github.com/zed-industries/zed` / `docs.rs/gpui` | `0.3.0` | `Apache-2.0` | **DEFER/REJECT.** Pre-1.0 Zed-centric API churn and immature standard desktop accessibility/IME ecosystem. |
| **`wxt`** | P3 | `github.com/wxt-dev/wxt` / `wxt.dev` | `0.21.5` | `MIT` | **ADOPT (Phase 3).** Unified Chromium MV3 + Firefox/Zen extension build with Native Messaging. |
| **`yt-dlp` / `FFmpeg`** | P4 | `github.com/yt-dlp/yt-dlp` / `ffmpeg.org` | External | PyInstaller GPLv3+ / LGPL-GPL | **ISOLATE AS OPTIONAL EXTERNAL SIDECARS.** Never linked or bundled in core installer. |
| **`librqbit`** | P5 | `github.com/ikatson/rqbit` / `docs.rs/librqbit` | `9.1.0` | `Apache-2.0` | **TENTATIVE ADOPT (Phase 5)** behind `ProtocolDriver` trait; re-verify BEP-19 WebSeed at Phase 5 kickoff. |
| **`wasmi`** | P6 | `github.com/wasmi-labs/wasmi` | `2.0.6` | `MIT/Apache-2.0` | **ADOPT (Phase 6, ADR-032)** as the default plugin runtime: interpreter, 16 crates, hello binary `2.15 MB`, MSRV `1.86`, `0` advisories at 2.0.6 (2 historical) `[EMP/3P]`. Must set `EnforcedLimits::strict()` + `allow_start_fn(false)` (defaults enforce nothing). |
| **`wasmtime`** | P6 fallback | `github.com/bytecodealliance/wasmtime` | `48.0.12` (LTS) / `52.0.0` | `Apache-2.0 WITH LLVM-exception` | **FALLBACK ONLY on the `48.x` LTS line (EOL 2028-08-20, MSRV `1.95.0`)** if spike `S6.10` proves `wasmi` too slow; hello binary `12.7 MB` (48) / `10.7 MB` (52); `52.x` needs rustc `1.98` > project MSRV; `137` all-time advisories (`54` RUSTSEC since 2026-06) `[EMP/3P]`. **`extism 1.42.0` REJECTED** (wraps wasmtime; we own the `PluginCapabilities` policy). |
| **`tokio-rustls`** | P6 | `github.com/rustls/tokio-rustls` | `0.26.6` | `MIT OR Apache-2.0` | **ADOPT** for the remote TLS acceptor (`default-features = false`, `aws_lc_rs`, `tls12`); already locked; `0` advisories `[EMP]`. |
| **`argon2` / `password-hash`** | P6 | `github.com/RustCrypto/password-hashes` | `0.6.0` / `0.6.1` | `MIT OR Apache-2.0` | **ADOPT** for API-key verifiers (`alloc`, `password-hash`; **no `rand` feature exists**); already locked via `ssh-key`; `0` advisories `[EMP]`. |
| **`rcgen`** | P6 | `github.com/rustls/rcgen` | `0.14.12` | `MIT OR Apache-2.0` | **PROMOTE behind `remote`** for `downdeck remote cert generate`: `default-features = false, features = ["aws_lc_rs", "pem"]` (**default features include `ring`**) `[SRC]`. |
| **`ratatui` / `crossterm`** | P6 | `github.com/ratatui/ratatui` / `crossterm-rs/crossterm` | `0.30.2` / `0.29.0` | `MIT` | **ADOPT in `dm-cli` feature `tui`** (`+268,800 B`; `0` advisories; ratatui-core filters control chars `[SRC]`). |
| **`cookie`, `governor`, `tower_governor`, `tokio-rustls-acme`** | P6 | — | `0.18.4` / `0.10.4` / `0.8.0` / `0.11.0` | MIT-family | **REJECTED/DEFERRED:** hand-rolled `Set-Cookie` and keyed token bucket (0 new crates); ACME deferred (no outbound ACME in Phase 6). |

---

## 2. Architecture Decision Records (ADRs)

### ADR-001: Encapsulated `HttpTransport` Trait (`hyper` + `hyper-util` + `hyper-rustls` + Isolated `quinn`/`h3` + `fast-socks5`) Over `reqwest`
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Deliver high-throughput segmented HTTP/1.1, HTTP/2, and HTTP/3 downloads with connect-time SSRF/DNS-rebinding defense, HTTP CONNECT + SOCKS5 proxies, manual per-hop redirect sanitization, and socket-level NIC binding.
- **Constraints:** Stable Rust `edition = "2024"`, MSRV `1.95`, zero `--cfg reqwest_unstable`, `MIT OR Apache-2.0`, zero cross-origin header leakage (`CVE-2026-64684`).
- **Decision:** Implement an internal `HttpTransport` trait backed by:
  1. `HyperH1H2Driver`: `hyper 1.13.1` + `hyper-util 0.1.21+` + `hyper-rustls 0.27.10` + `socket2 >= 0.6.3` + `fast-socks5 1.0.0`.
  2. `QuinnH3Driver`: `quinn 0.11.12` (`default-features = false`, `rustls-aws-lc-rs`) + **`h3 0.0.9`** + **`h3-quinn 0.0.12`**, isolated as an opt-in / auto-fallback driver (`H3 -> H2 -> H1.1` with host circuit breaker).
  3. Manual per-hop redirect engine in `dm-net` (max 10 hops, connect-time IP check per hop, cross-origin stripping of `Authorization`, `Cookie`, `Proxy-Authorization`, and sensitive headers).
- **Trade-offs:** ~400–600 LOC of explicit connector/redirect code vs `reqwest`, in exchange for deterministic security, zero unstable compiler flags, and unified transport for both downloads and local IPC clients.
- **Risks:** `h3 0.0.9` pre-1.0 API churn or QUIC server quirks (contained behind the circuit breaker & feature module).
- **Verification:** Local mock-server tests covering H1.1, H2, H3, UDP-blocked fallback, SOCKS5/HTTP proxy tunneling, cross-origin 307/308 header stripping, and private-IP redirect rejection.

### ADR-002: `rustls` with `aws-lc-rs` Exclusively (`rustls-platform-verifier`, Zero `ring`, Zero TLS-Impersonation Forks)
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Select a fast, memory-safe, post-quantum-ready TLS stack compatible with `-D warnings` and cross-platform trust stores.
- **Constraints:** `rustls 0.23.48` officially deprecated `ring::default_provider()` due to missing PQ support; `quinn 0.11.12` enables `rustls-ring` by default; no weakened certificate validation or anti-bot bypass.
- **Decision:** Standardize on `rustls >= 0.23.49` (with `features = ["aws_lc_rs", "logging", "prefer-post-quantum", "std", "tls12"]`) + `aws-lc-rs >= 1.19.0` + `rustls-platform-verifier 0.7.1`. Explicitly disable `quinn` default features (`features = ["runtime-tokio", "rustls-aws-lc-rs", "platform-verifier", "bloom"]`) and ban `ring` in `deny.toml` (`[graph].targets` covering all 6 Tier-1 targets) so **zero** `ring` code is ever compiled or linked on any Tier-1 target (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`). *(Lockfile Transparency Note: upstream `quinn-proto 0.11.19` declares a non-optional `[target.'cfg(all(target_family = "wasm", target_os = "unknown"))'.dependencies.ring]` entry, so `Cargo.lock` retains an inactive `wasm32-unknown-unknown`-only metadata entry for `ring 0.17.14` that is never compiled or linked on any Tier-1 target.)* Document Windows build prerequisites: MSVC + NASM/`prebuilt-nasm` on `x86_64`, and MSVC + VS `clang-cl` on Tier-1 Windows `aarch64`. Reject custom BoringSSL/uTLS impersonation forks.
- **Trade-offs:** Requires `clang-cl` on Windows ARM64 CI/dev setups; cannot spoof Chrome JA4 fingerprints on anti-bot gates (addressed legitimately via browser + Smart Refresh).
- **Risks:** CI matrix breakage on Windows ARM64 if `clang-cl` is misconfigured.
- **Verification:** CI matrix builds on Windows (`x86_64`, `aarch64`), macOS (`aarch64`, `x86_64`), Linux (`x86_64`, `aarch64`), `cargo deny check` (`[graph].targets`) and `cargo tree --target <tier1> -i ring` asserting zero matches on all 6 Tier-1 targets, and negative TLS cert tests.

### ADR-003: `rusqlite >= 0.44.0` (Bundled SQLite `3.55.0`) + Single-Writer Actor Over `sqlx`
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Persist download state, segment checkpoints, rules, and 50,000+ permanent searchable history entries in a portable single-file DB.
- **Constraints:** Must remediate `RUSTSEC-2026-0459` (SQLite `< 3.54.0`), `< 25 MB` daemon idle RAM, `< 50 ms` FTS5 p95 search at 50k+ rows.
- **Decision:** Use `rusqlite >= 0.44.0` (`features = ["bundled"]`, pulling `libsqlite3-sys 0.41.0` / SQLite `3.55.0`, MSRV `1.89`) in WAL mode, fronted by a dedicated **single-writer actor** (`BEGIN IMMEDIATE`) and a small read-only connection pool.
- **Trade-offs:** Dedicated OS writer thread instead of async driver; eliminates `SQLITE_BUSY` write races, slashes compile time, and avoids `sqlx` offline query cache overhead.
- **Risks:** WAL bloat if readers hold open snapshots (mitigated by bounded short read transactions + periodic passive/truncate checkpoints).
- **Verification:** `cargo-audit` gate, 50k-row FTS5 latency benchmark (`< 50 ms` p95), `SIGKILL` crash-loop verification.

### ADR-004: OS-Secured Local IPC (UDS / Custom Windows `NamedPipeListener`) Serving Versioned `axum` HTTP + WebSocket API
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Connect `dm-daemon` to `dm-cli`, Desktop UI (Phase 2), Native Messaging shim (Phase 3), and Remote Web UI (Phase 6) with zero unauthenticated localhost exposure.
- **Constraints:** Same-user OS isolation, live throttled event streaming, `< 25 MB` daemon RAM, zero `protoc` tooling overhead.
- **Decision:** Serve a versioned `axum 0.8.9` HTTP + WebSocket JSON API over Unix Domain Sockets (`0600` dir/socket) on Unix and a **custom `NamedPipeListener` implementing `axum::serve::Listener`** (with explicit current-user SID DACL via `windows-sys` and concurrent pipe-instance rotation) on Windows, layered with a per-session bearer token in a user-only runtime file. Local clients (`dm-cli`, Tauri Rust bridge) connect via `hyper`/`hyper-util` + `tokio-tungstenite 0.29.0` over UDS/Named Pipes (no `reqwest`).
- **Trade-offs:** ~180 LOC of platform listener/client boilerplate vs `127.0.0.1` TCP, eliminating local-port CSRF/DNS-rebinding and multi-user hijacking.
- **Risks:** Windows Named Pipe concurrency bugs (`ERROR_PIPE_BUSY`) if next pipe instance isn't created before yielding accepted stream (explicitly solved in `06_DAEMON_IPC_AND_CLI_CONTRACT.md`).
- **Verification:** Cross-user ACL rejection test, bearer-token rejection test, 50-concurrent-client pipe burst test, WebSocket backpressure test.

### ADR-005: `Tauri v2` (`>= 2.13.1`) Thin Desktop Shell with Tray-Destroy & Portable Mode
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Deliver an accessible, high-density cross-platform desktop UI (`< 20 MB` installer, `< 40 MB` tray-idle RAM, `< 180 MB` active RAM, `60 fps` 50k-row virtualized tables) under `MIT OR Apache-2.0`.
- **Constraints:** Strict permissive license (disqualifies Slint), accessibility/IME maturity (defers GPUI `0.3.0`), mitigation of `CVE-2026-42184` and `CVE-2026-95623..95627`.
- **Decision:** Use `Tauri v2 >= 2.13.1` as a thin IPC client to `dm-daemon`:
  1. Destroy WebView window (`window.destroy()`) on tray minimize; recreate via `WebviewWindowBuilder` on restore.
  2. Portable mode via `AppDirectoriesOverride` on `Context::config_mut()`; leave `WebviewWindowBuilder::data_directory` unset (so it inherits `app_local_data_dir`) or resolve from `app.path().app_local_data_dir()`. **Platform Caveat:** macOS WKWebView does not support arbitrary `data_directory` paths—portable mode on macOS isolates `dm-daemon` DB/config/logs in `./data/` and uses `profileIdentifier` for WKWebView isolation while documenting macOS OS WebKit cache behavior.
  3. Security hardening: exclude `tauri-plugin-http`; exclude frontend `tauri-plugin-fs` write scope (validate dialog paths in `dm-daemon` per `CVE-2026-95627`); pin `tauri-plugin-updater >= 2.12.0` (`CVE-2026-95624`/`95625`); strict CSP forbidding `data:`/`blob:` in `script-src` (`CVE-2026-95626`); block all external navigations via `on_navigation` (`CVE-2026-42184`).
- **Trade-offs:** Empirical cold window restore from tray is `~350–400 ms` on Windows WebView2 (measured `349–364 ms` in M2.2; target `< 500 ms`, replacing the earlier unmeasured `150–300 ms` estimate); active window uses OS WebView memory (`< 180 MB` de-duplicated: Windows `WorkingSetPrivate`, Linux PSS, macOS `phys_footprint`, with raw `sum(WorkingSet64)` always reported alongside); tray-idle enforces strict `sum(WorkingSet64)` `< 40 MB` (decimal MB).
- **Risks:** Linux WebKitGTK Wayland quirks (mitigated via Phase 2 Wayland CI/smoke matrix).
- **Verification:** OS RSS measurements (tray vs active), portable-mode filesystem write trace, CSP/navigation security tests.

### ADR-005 Addendum (Phase 2): Signed-Manifest Updater — `tauri-plugin-updater` Rejected
- **Status:** `ACCEPTED` (Phase 2 JIT Gate, Principal Architect review; Gate 0.1 / design D2 Option 1 **LOCKED**)
- **Problem:** `tauri-plugin-updater 2.14.1` has an unconditional `reqwest ^0.13` dependency and its default `rustls-tls` feature enables `rustls` with `ring` (verified via crates.io metadata and `cargo tree` on Windows x64, macOS ARM64, Linux x64: defaults -> `ring v0.17.14` + `reqwest v0.13.5`; `default-features = false` -> `reqwest` remains with no TLS provider). This violates ADR-001 (no `reqwest`) and ADR-002 (no `ring`/`openssl`/`native-tls`). Independently, the plugin authenticates only binary bytes, not the manifest (`CVE-2026-95625`), and accepts a frontend `allowDowngrades` flag (`CVE-2026-95624`); neither advisory lists a patched version.
- **Decision:** Do **not** ship `tauri-plugin-updater`. The desktop Rust backend implements update verification itself:
  1. Manifest and installer are fetched **through `downdeck-daemon`** (`POST /v1/downloads` with `expected_checksum`), i.e. over the audited `dm-net` stack (`hyper` + `rustls` + `aws-lc-rs` + platform verifier, SSRF/redirect hardening). The desktop binary contains no HTTP/TLS client.
  2. `update-manifest.json` carries a detached minisign (Ed25519) signature over the **manifest bytes**, verified with `minisign-verify 0.3.2` (zero dependencies) against a compiled-in public key.
  3. Strict monotonic policy: `version > running_version` **and** `version >= persisted highest_seen_version`; `issued_at` non-regressing; channel match.
  4. The installer's SHA-256/BLAKE3 must equal the signed manifest entry and its own minisign signature must verify before any user-consented OS-installer handoff.
  5. No updater IPC or downgrade parameter is exposed to the WebView.
- **Key custody (OQ-06):** the maintainer (`MFayizE`) owns the release minisign key (GitHub protected Environment). Phase 2 development uses a clearly labelled dev/test public key that release builds refuse. Builds are unsigned pre-releases (with `SHA256SUMS` + SLSA provenance) until Authenticode / Developer ID certificates exist (pre-v1.0). Amended by the owner on 2026-12-26: from 0.2.0 on they are full releases, still unsigned.
- **Trade-offs:** ~500 LOC of Rust + tests; no in-place macOS `.app` replacement in Phase 2 (handoff to installer/DMG; in-place replacement deferred).
- **Verification:** desktop `cargo deny check` and `cargo tree --target <tier1> -i ring|reqwest|openssl|native-tls` zero matches on all 6 Tier-1 targets; negative tests for downgrade, unsigned/tampered manifest, and forged-version-with-old-installer.
- **Related lock (Gate 0.2):** `apps/desktop/src-tauri` is **excluded** from the root Cargo workspace with its own `Cargo.lock` and `deny.toml` (identical bans over all 6 Tier-1 targets); `tauri-plugin-http` is never shipped; `tauri-plugin-opener`/`-dialog`/`-notification` are invoked from Rust commands only (no `@tauri-apps/plugin-*` npm packages, no `opener:*`/`dialog:*` WebView capabilities).

### ADR-006: Strict Process-Boundary Isolation for Copyleft & Proprietary Sidecars
- **Status:** `ACCEPTED` (Stage 0A Locked)
- **Problem:** Support optional streaming media muxing (`yt-dlp`, `FFmpeg`) and proprietary archive extraction (`UnRAR`) without violating `MIT OR Apache-2.0`.
- **Constraints:** Core workspace and default installer must remain strictly permissive.
- **Decision:** Never link or bundle copyleft/proprietary binaries in core installers. Invoke optional user-installed/user-consented external tools strictly via `std::process::Command` with explicit argument arrays (zero shell interpolation) and clear license disclosures.
- **Trade-offs:** Optional one-click user setup step for media/RAR extras; preserves `< 20 MB` installer and clean legal posture.
- **Verification:** `cargo-deny` license check failing CI on any GPL/LGPL/proprietary crate; installer manifest audit.

---

### ADR-007: Adaptive Concurrency Controller (Throughput-Delta + AIMD + Tail Hedging + Priority Classes)
- **Status:** `ACCEPTED` (Stage 0B Locked)
- **Problem:** Static connection counts (IDM's fixed 8/16/32) trigger modern WAF `403`/`429` bans, waste TLS handshakes on fast HTTP/2 CDNs, and cannot prioritize media headers for preview.
- **Constraints:** Must saturate `>= 1 Gbps`, respect server rate limits and per-host policies, support non-range servers cleanly, and allow sequential/head+tail streaming preview without rewriting the scheduler in Phase 4.
- **Decision:** Implement an event-driven **Adaptive Segmentation & Priority Scheduler** in `dm-core`:
  - Starts conservatively (1 stream on initial probe; ramps to 2 once `Accept-Ranges: bytes` + `Content-Length >= 2 MiB` is confirmed).
  - Evaluates EWMA throughput & RTT every `2.0 s` probe epoch: scales up by `+1` stream (up to per-host cap, default `8`, configurable `1..16`) **only** when marginal aggregate throughput rises by `>= 10%` and error/stall rate is zero.
  - Applies multiplicative backoff (`target = max(1, target / 2)`) and honors `Retry-After` on `429`/`503`/`403` rate-limit signals or sustained throughput regression (`> 15%` drop across 2 epochs).
  - Supports **dynamic in-half splitting** when remaining bytes `>= 1 MiB` and **tail-chunk hedging** (at most 1 hedged duplicate fetch for the final stalled chunk when throughput `< 20%` of download EWMA for `>= 3 s`, discarding duplicate bytes safely).
  - Integrates three **range priority classes** (`NormalSegmented`, `Sequential`, `HeadTailPreview` prioritizing first `2%` + last `2%` capped at `<= 16 MiB` each before filling the middle).
- **Trade-offs:** Slightly slower ramp on tiny `< 5 MB` files (where 1–2 connections already finish in milliseconds) in exchange for zero WAF bans and optimal steady-state saturation on large files.
- **Risks:** Oscillating stream counts on bursty wireless links (mitigated via hysteresis: 2-epoch confirmation window + 4 s cooldown after scale-down).
- **Verification:** Deterministic local mock-server tests simulating per-connection throttling, IP-level caps, `429 Retry-After` storms, slow-tail stalls, and non-range streams.

### ADR-008: Bounded Coalesced Positioned Disk Writer + Filesystem Probing + `blake3::hazmat` Merkle Block-Hash Journal
- **Status:** `ACCEPTED` (Stage 0B Locked)
- **Problem:** Avoid IDM's 99% rebuild freeze and double disk usage while preventing HDD thrashing, memory spikes on 1 Gbps+ links, exFAT zero-fill stalls, 99% full-file re-reads on 10–50 GB downloads, and silent crash corruption.
- **Constraints:** Per-download RAM buffer `<= 16 MB` default (`<= 32 MB` max), `O(1)` same-volume completion rename (`< 50 ms`), `0` silent byte corruptions, `<= 8–16 MB` uncheckpointed crash window.
- **Decision:**
  - Write directly into a single `<final_name>.ddpart` file on the target volume using a dedicated I/O writer thread pool (`FileExt::write_all_at` on Unix, `FileExt::seek_write` on Windows, behind a `StorageBackend` trait leaving an opt-in slot for Linux `io_uring` if benchmarked worthwhile later).
  - Buffer incoming `bytes::Bytes` slices in a per-download **bounded coalescing write-back buffer** (default `16 MB`, per-segment flush at `512 KB`–`1 MB` aligned boundaries, async backpressure via bounded Tokio channel when full).
  - Probe target filesystem via `dm-platform`: unprivileged `FSCTL_SET_SPARSE(TRUE)` + `SetEndOfFile` on NTFS (best-effort `SetSparse = FALSE` at finalize; never `SetFileValidData`), `F_PREALLOCATE` on APFS, `fallocate` on ext4/XFS/Btrfs, lazy chunked growth on exFAT, and upfront fail-fast 4 GiB check on FAT32.
  - Compute each completed `1 MiB` (`2^10` BLAKE3 chunks) aligned block's subtree **chaining value** via **`blake3 1.8.9` `blake3::hazmat::HasherExt`** (`set_input_offset` + `finalize_non_root`), advancing `verified_cursor` **strictly at completed `1 MiB` block boundaries (plus final EOF partial block)**, committing durable checkpoints (`sync_data()` barrier -> SQLite WAL `BEGIN IMMEDIATE` commit) every `8 MiB` or `2 s`. At 100%, fold stored chaining values in RAM via `merge_subtrees_non_root` / `merge_subtrees_root` to produce the exact standard `blake3::hash()` in `< 1 ms` with **zero disk re-read** (linear disk read pass runs ONLY if user explicitly requests `SHA-256`/`SHA-512`/`MD5`). Finalize via `sync_data()` -> OS MOTW -> OS TOCTOU-safe non-clobbering atomic rename (with Windows Defender sharing-violation backoff retry) -> DB `Completed` commit.
- **Trade-offs:** Uses `blake3::hazmat` (requires strict `proptest` equivalence against `blake3::hash()` across edge sizes); eliminates both temp-file concatenation AND 99% full-file re-read overhead!
- **Risks:** Windows `FileExt::seek_write` mutates the OS file pointer if shared across threads—mitigated by confining each open `.ddpart` file handle strictly to a single serialized writer task/thread per download.
- **Verification:** `proptest` equivalence of `hazmat` Merkle fold vs `blake3::hash()` (`0`, `1`, `1024`, `1 MiB - 1`, `1 MiB`, `1 MiB + 1`, multi-MiB + tail); `SIGKILL` crash-loop tests; corrupt-byte injection tests; 10 GB completion rename timing (`< 50 ms`).

### ADR-009: Acyclic Multi-Crate Rust Workspace (`dm-platform` -> `dm-core` -> `dm-net`/`dm-storage`/`dm-db` -> `dm-ipc` -> `dm-daemon`/`dm-cli`)
- **Status:** `ACCEPTED` (Stage 0B Locked)
- **Problem:** Keep compile times fast, enforce strict separation of pure domain logic from OS/network/DB I/O, and enable Phase 2–6 clients without pulling daemon/HTTP server dependencies into thin clients.
- **Constraints:** Acyclic Cargo dependency graph, `dm-core` testable purely in-memory with zero OS/network/DB dependencies, clean boundary for `dm-protocol` wire types shared by `dm-daemon`, `dm-cli`, and Tauri Rust bridge.
- **Decision:** Split the workspace into focused crates: `dm-protocol` (shared versioned IPC DTOs/events), `dm-platform` (OS abstractions), `dm-core` (pure state machine, adaptive scheduler, routing/template rules, trait definitions), `dm-net`, `dm-storage`, `dm-db`, `dm-ipc`, `dm-daemon`, `dm-cli` (see `02_SYSTEM_ARCHITECTURE_AND_WORKSPACE.md`).
- **Trade-offs:** Slightly more `Cargo.toml` boilerplate than a single monolith crate; dramatically faster incremental compilation, cleaner unit/property tests, and tiny `dm-cli` / Tauri client binaries.
- **Verification:** `cargo tree` acyclicity & boundary audit (asserting `dm-core` depends on zero OS/SQLite/Hyper crates; `dm-cli` depends on zero SQLite/Axum-server crates).

### ADR-009 Addendum (Phase 3): 10th Workspace Crate `dm-native-host`
- **Status:** `ACCEPTED` (Phase 3 Gate 1 approved 2026-12-20; Gate 2)
- **Change:** the acyclic workspace grows from 9 to **10 crates** with `crates/dm-native-host` (library + `downdeck-native-host` binary). Allowed internal dependencies: `dm-protocol`, `dm-ipc` (`client`), `dm-platform`. It is an additional *client-side* leaf (like `dm-cli`); `dm-daemon` never depends on it. `dm-cli` and `apps/desktop` may depend on its **library** (registrar/plan renderer) so there is exactly one implementation of the registration logic.
- **Forbidden in its graph (CI-asserted on all 6 Tier-1 targets):** `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `rustls`, `axum`, `clap`, `tauri`, `dm-core`, `dm-db`, `dm-net`, `dm-storage`. Measured prototype: `987,136 B` raw / `333,940 B` LZMA, 139 crates, 0 forbidden crates.
- **Verification:** `native-host-boundary` CI job; `cargo tree -p dm-native-host`; existing workspace jobs cover it automatically.

### ADR-010: Native Messaging Host = Dedicated Tiny Crate/Binary (`dm-native-host` → `downdeck-native-host`)
- **Status:** `ACCEPTED`
- **Problem:** Native Messaging manifests carry only `path` (no arguments); Chrome passes `argv[1] = chrome-extension://<id>/` (+ `--parent-window=<hwnd>` on Windows), Firefox passes `argv[1] = manifest path`, `argv[2] = add-on id`. Framing is a 32-bit native-order length + UTF-8 JSON; host→browser is capped at 1 MB (Chrome).
- **Decision:** a dedicated binary (not a `downdeck` subcommand, not a wrapper script, not the daemon). `u32` little-endian frames; inbound cap `2 MiB` checked before allocation; outbound cap `512 KiB`; explicit duplicate-key rejection; closed typed protocol `native_protocol_version: 1` with `deny_unknown_fields`; caller verification before any I/O; session-scoped `abort_handoff`; `start_paused` allowed, `dest_dir`/`proxy`/`allow_private_network`/`max_bps`/`max_conns`/`priority_mode`/`expected_checksum` never forwarded; the host never spawns the daemon except on an explicit user-gesture `start_daemon`.
- **Rejected:** `downdeck native-host` subcommand (cannot receive a subcommand argument; `clap` + help text on stdout would corrupt the stream), `.bat`/`.sh` wrappers (Chrome routes non-`.exe` through `cmd.exe`; cannot select portable mode), host-in-daemon (browser lifetime must not own the daemon).
- **Amendment proposed (`browser-capture-without-setup`, not yet accepted):** `start_daemon` may also be sent without a gesture while automatic capture is on, at most once in `60 s`. At the first accepted download of a session the host starts `downdeck-desktop --background`. `confirm` answers `matches`.
- **Verification:** real-process integration tests against a real daemon; `fuzz_native_frame`/`fuzz_native_sanitize`; stdout-purity test; 6-target boundary job. Detail: `openspec/changes/phase-3-browser-integration/design.md` §3.

### ADR-011: Extension Stack = WXT 0.21.5 + Svelte 5 + Vite 8, Own Lockfile, Strict CSP, Reproducible Zips
- **Status:** `ACCEPTED`
- **Decision:** `apps/extension` (WXT `0.21.5`, `@wxt-dev/module-svelte 2.0.5`, Svelte `5.61.1`, Vite `8.4.4`, TypeScript `~6.0.3`), exact pins, `npm ci --ignore-scripts`, no coupling to `apps/desktop` (a CI `check-token-parity.mjs` compares the design tokens instead of sharing a package). Firefox **must** be built with `--mv3` (WXT defaults to MV2 and drops `optional_host_permissions`) and must not carry `minimum_chrome_version`. Extension-page CSP: `default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`. `webextension-polyfill` (MPL-2.0) and `@types/chrome` are not used; `web-ext` (MPL-2.0) is a CI-only lint tool.
- **Verified `[EMP]`:** candidate tree 184 packages, `npm audit` 0, only install script = optional `fsevents`, Firefox extension zip byte-identical across two clean builds (WXT's `-sources.zip` is not; AMO sources use `git archive`).
- **Verification:** security gate R-1..R-14, `extension-reproducibility` job, `web-ext lint`.

### ADR-012: Native Messaging Registration — Explicit, Per-User, Marker-Safe, Portable-Isolated
- **Status:** `ACCEPTED`
- **Decision:** one host name `io.github.mfayize.downdeck.native_host`; only `downdeck native-host install|uninstall|status` (and four Desktop commands) write registrations, always after a printed plan. Per-user targets only (Chrome/Brave-on-Windows `HKCU\Software\Google\Chrome\NativeMessagingHosts`, Edge `HKCU\Software\Microsoft\Edge\…`, Firefox `HKCU\SOFTWARE\Mozilla\…`, Chromium `HKCU\Software\Chromium\…`, plus the documented macOS/Linux directories); Chromium manifests use `allowed_origins`, Firefox manifests use `allowed_extensions`. Standard mode registers a stable per-user host copy; Portable mode registers `<root>/downdeck-native-host` beside `.portable` (Windows manifests stay inside the root; the registry value is the only outside write). Marker description enables safe `uninstall`; `foreign` entries are never touched. Snap/Flatpak are reported `unsupported-sandbox`. Brave macOS/Linux placement is unresolved by evidence (brave-core vs KeePassXC disagree) and is settled empirically in M3.4.
- **Verification:** golden manifests, HKCU round trip, 0-write portable invariant test, manual matrix on Chrome/Edge/Brave (+ Firefox in CI).

### ADR-013: Safe Interception — Positive-GET Evidence, Commit-After-Confirm, Fail-Open
- **Status:** `ACCEPTED`
- **Decision:** `DownloadItem` has no HTTP method; auto-capture therefore requires opt-in `webRequest` + host access to keep a `120 s`/`256`-entry method cache with redirect-chain taint, and **no cache entry means no interception**. Effective URL is `(finalUrl && finalUrl.length > 0) ? finalUrl : url`. The browser copy is cancelled only after `confirm{commit:true}`; every failure after `enqueue` sends `abort_handoff` first; saturated queues fail open at once (`queue_full`). The service worker is stateless (`storage.local`/`session`), the native port is on-demand with a `20 s` idle close and a `60 s` alarm, never always-open.
- **Amendment proposed (`browser-capture-without-setup`, not yet accepted):** capture needs no opt-in. `webRequest` is a required permission, like the access to all sites (decision of the owner, 2026-12-25, for the button on videos). Without knowledge of the request, the daemon must receive the file the browser reported (`matches: "yes"`); no such proof still means no interception.
- **Verification:** spikes S3–S6; Playwright corpus (POST/PRG/one-time URL, daemon killed mid-handoff, queue full); fail-open table tests.

### ADR-014: Default-Deny Credential Handoff, Host-Side Sanitization, No Private Windows
- **Status:** `ACCEPTED`
- **Decision:** cookies read per exact URL + store (`item.cookieStoreId` first on Firefox) via the optional `cookies` permission only after consent (trusted host list or per-action); never persisted; `Authorization` off by default (per-host opt-in + per-download confirmation); the host rebuilds headers from a 5-name allowlist, rejects CR/LF/NUL/non-ASCII/duplicates, drops everything else; daemon backstop (denylist, `32` headers/`16 KiB`) and cross-origin `Referer` trimming added additively; `incognito: "not_allowed"`.
- **Verification:** sanitizer property tests/fuzz; cross-origin redirect test; secret-persistence scan; no-cookie-without-consent unit tests.

### ADR-015: Zero-Persistent-Injection LinkGrabber v1 and 1-Click Smart Refresh
- **Status:** `ACCEPTED`
- **Decision:** no content scripts; `scripting.executeScript` of a bundled static collector only on a user gesture under `activeTab` (context-menu clicks grant it on both browsers); `linkgrabber.html` extension page with presets, time-sliced regex, dedup, bounded sequence generator, chunked batch send; Smart Refresh arms a 5-minute state, validates `referrer` as `http(s)` before `tabs.create`, and relies on the daemon's identity verification (`409 RefreshIdentityMismatch` ⇒ fail open). Phase 4 keeps nested packages/clipboard/gallery.
- **Amendment proposed (`browser-capture-without-setup`, not yet accepted):** one script may run without a gesture, the button on videos. It is registered at run time and can be switched off. `<all_urls>` is a required host permission (decision of the owner, 2026-12-25), so the button is there from the start. The manifest still declares no `content_scripts`.
- **Verification:** LinkGrabber stress/limit tests; Refresh E2E incl. wrong-file `409`.

### ADR-016: Phase 3 Threat Model, Test Matrix, CI/Release Gates
- **Status:** `ACCEPTED`
- **Decision:** threats T1–T14 (see `07`); layered tests (Rust unit/property/fuzz, real-process integration, extension Vitest, static gate R-1..R-14, Playwright E2E, manual matrix); CI jobs `native-host-boundary`, `extension-ci`, `extension-reproducibility`, `native-host-release-ids`, extension E2E; `release.yml` ships the host as a Tauri `externalBin` and in portable archives plus `dist-chrome.zip`, `dist-firefox.zip`, deterministic `sources-firefox.zip`, provenance; installer gate unchanged (`< 20 MB`, AppImage `< 120 MB`).

### ADR-027: Remote Listener = Second Transport for the Same Handlers (Opt-In, TLS-Only, Fail-Closed)
- **Status:** `ACCEPTED` (Phase 6 Gate 1/2 approval)
- **Decision:** `dm-ipc` feature `remote` + `dm-daemon` flags `--listen-remote`, `--tls-cert`, `--tls-key`, `--public-origin`, `--trust-proxy`, `--trusted-proxy-cidrs`, `--insecure-allow-plaintext-remote`, `--remote-admin`, `--remote-dest-root`. `tokio-rustls 0.26.6` over `rustls 0.23.49` (`aws_lc_rs`, no `ring`), ALPN `h2`/`http/1.1`, `10 s` handshake timeout, `256` connections. Separate middleware stack; local stack untouched. `rcgen 0.14.12` with `default-features = false, features = ["aws_lc_rs","pem"]`. Startup refusals: plaintext non-loopback, group/world-readable key, zero keys.
- **Evidence `[EMP]`:** scratch listener `+491,520 B`, `0` new locked crates, `0` banned crates and single `h3 v0.0.9` on 6 targets, h2 served to curl.

### ADR-028: Remote Authentication, Sessions, Scopes & Rate Limiting
- **Status:** `ACCEPTED`
- **Decision:** `ddk_<id8>_<secret43>` keys with Argon2id PHC verifiers (SQLite), scopes `read`/`control`/`admin` + `local-only` class, deny-by-default static route table, P1 cost control (`>256`-byte pre-reject, `spawn_blocking` + `Semaphore(4)`, verified-key cache `<=64`/`60 s` with constant-time linear scan), uniform `401`, per-IP lockout, `__Host-downdeck_session` + `X-Downdeck-CSRF` + exact `Origin` (login included), remote WS sub-caps `8`/`4` inside `32`, `--trusted-proxy-cidrs` right-to-left walk, `--remote-dest-root` jail on all path-bearing routes.
- **Verification:** route-completeness + scope-matrix tests, brute-force/timing/CSRF/WS-origin/spoofed-XFF suites, `fuzz_remote_auth_header`, `fuzz_cookie_header`.

### ADR-029: `apps/web` — Svelte 5 + Vite 8, Same-Origin Embedded, Strict CSP
- **Status:** `ACCEPTED`
- **Decision:** exact pins (svelte `5.61.1`, vite `8.4.4`, ts `~6.0.3`, vitest `5.1.2`), own lockfile, `npm ci --ignore-scripts`, CSP with `img-src 'self'`, `check-web-security.mjs` (`W-1`…`W-9`) + token parity, embedded via `include_bytes!` behind `web-ui`. Budgets JS gz `<=120 KB`, CSS gz `<=20 KB`. `[EMP]` scratch: `14.76 kB` gz, `npm audit` 0.

### ADR-030: `downdeck --remote` / `downdeck tui`
- **Status:** `ACCEPTED`
- **Decision:** features `remote` (+`2.86 MB`) and `tui` (+`268,800 B`) in `dm-cli`; env-only token; HTTPS-only; `--pin-sha256` via a custom `ServerCertVerifier` that checks the leaf hash, validity and **delegates handshake signature verification** to `aws-lc-rs`; no skip-verify; TUI sanitizer. `dm-cli` thin-client boundary preserved (whitelisted TLS/TUI crates only).

### ADR-031: Headless Packaging — Digest-Pinned Distroless OCI + systemd
- **Status:** `ACCEPTED`
- **Decision:** `gcr.io/distroless/cc-debian13:nonroot@sha256:<digest>` (arm64 CI binary needs `GLIBC_2.39`; `cc-debian12`/`debian:12-slim` fail, alpine/static fail `[EMP]`), `USER 65532:65532`, read-only rootfs, exec healthcheck `downdeck --portable /data status`, GHCR multi-arch on native runners with `actions/attest`, hardened systemd templates.
- **As shipped:** the healthcheck is `downdeck --portable /data --no-autostart daemon status`; `publish-oci` builds `arm64` under QEMU on an `amd64` runner, and native images for both architectures are built and smoke-tested by `ci.yml` `container-ci`.
- **Evidence `[EMP]`:** hardened run idle `2.85 MiB`, `SIGTERM` exit `0` in `475 ms`.

### ADR-032: WASM Plugin SDK — Out-of-Process `wasmi` Host
- **Status:** `ACCEPTED`
- **Decision:** `crates/dm-plugins` (13th crate) + `downdeck-plugin-host`; `wasmi 2.0.6` with `EnforcedLimits::strict()`, `allow_start_fn(false)`, fuel (default costs), `StoreLimits`, `.wasm <= 8 MiB`; zero WASI; `u32`-LE framed stdio v1; mediated `fetch` (no filesystem import) through the daemon's shared transport; Ed25519-signed, SHA-256-approved packages; `wasmtime 48.x` LTS only as a spike-gated fallback.

### ADR-033: Phase 6 Size, Boundary & Feature-Gating Budget
- **Status:** `ACCEPTED`
- **Decision:** default `downdeck-daemon <= 23.0 MB`; `remote+web-ui <= 24.0 MB`; `downdeck <= 8.0 MB` (raised from `7.0 MB` at M6.4 for the TUI); `downdeck-plugin-host <= 4.0 MB`; OCI `<= 100 MB`; Desktop installers `< 20 MB` with no growth above `0.05 MB`; idle RSS `< 25 MB` (remote off) / `< 30 MB` (remote on, `[UNV→S6.2]`); banned-crate/`h3`/`audit`/`deny` gates run with and without each new feature.

### ADR-034: Native Stream Engine — `shiguredo_mp4` Behind a Guard, In-House HLS/DASH/TS
- **Status:** `ACCEPTED` (Phase 7 Gate 1, `OD-7.1`)
- **Decision:** `dm-protocols::stream` plans, fetches, decrypts and remuxes on-demand streams. `shiguredo_mp4 =2026.5.0` (`Apache-2.0`, 0 dependencies, 0 `unsafe`) is the only new crate in the default Linux daemon (370 → 371). Our box splitter and sample-count guard run before it; a metadata-only first pass finds the exact `moov` size for faststart. HLS, DASH (`roxmltree`) and TS parsing are in-house and fuzzed. Clear `AES-128` uses the locked `aws-lc-rs`.
- **Evidence `[EMP]`:** a 112-byte segment made the unguarded crate allocate 1,491 MiB; Apple fMP4 and TS reference streams remuxed and decoded in Chrome.
- **Rejected:** `shiguredo_m3u8` (canary only), `mpeg2ts-reader`, `mpeg2ts`, `m3u8-rs` (`chrono`), `dash-mpd` (`reqwest`), linking FFmpeg.
- **SLO:** assembly at `>= 150 MB/s` replaces the 50 ms completion target for stream jobs only.

### ADR-035: JavaScript Runtime for `yt-dlp` and Sidecar Updates
- **Status:** `ACCEPTED` (`OD-7.2`)
- **Decision:** managed Deno `v2.9.9` (minimum `2.8.1`), installed only after a prompt and checked against the release checksum file and the GitHub digest; one file is extracted from the archive. A user may instead approve a local Deno `>= 2.8.1` or Node `>= 22`. `yt-dlp` always receives `--no-js-runtimes --js-runtimes <name>:<verified absolute path> --no-remote-components`, because on Windows it otherwise searches the working directory. Updates are explicit, have a minimum version, and keep one version for rollback.
- **Rejected:** QuickJS-NG (no Windows arm64 build, no checksum file), bundling a runtime, silent updates.

### ADR-036: Metered-Network Policy
- **Status:** `ACCEPTED` (`OD-7.3`, option C)
- **Decision:** off by default, one suggestion, unknown means not metered. Windows uses a small hand-written `INetworkCostManager` interface over `windows-sys`; Linux uses the locked `zbus 6.8.0`; macOS uses `nw_path_monitor` with `block2 0.6.2`. The code sits behind the `dm-platform` feature `metered`, which only `dm-daemon` enables.
- **Dependency effect:** 0 crates on Linux and Windows; `block2`, `objc2` and `objc2-encode` (all `MIT`) on macOS.
- **As built (`M7.3`):** the daemon asks every `15 s`, and only while the setting is on, while it holds a download it paused itself, or while a download runs. Polling replaced change signals after spike `S7.7`: one property read costs about `1 ms`, needs no second state machine, and finds NetworkManager again after a restart. Each question has a limit of `2 s`. CI checks the boundary on all six targets (`.github/ci/check-metered-boundary.sh`), with deliberate violations. The desktop app contains `zbus` and `objc2` through Tauri itself, so for it the check covers the feature, not the crates.
- **Rejected:** WinRT through `windows`, on by default, a hand-built Objective-C block.

### ADR-037: `downdeck mcp` — Thin Stdio Server
- **Status:** `ACCEPTED` (`OD-7.4`)
- **Decision:** a JSON-RPC server in `dm-cli` over `serde_json` and `dm-ipc`, with 0 new crates. It supports revisions `2025-11-25` (handshake) and `2026-07-28` (stateless). Four read tools by default; three write tools only with `--allow-write`; destructive and configuration actions never. Not built into the container.
- **Rejected:** `rmcp 3.16.0` (+1,222,208 B on `arm64`, 10 crates), HTTP transport.

### ADR-038: Sub-Path Hosting, Installable Web UI and Remote Hand-Off
- **Status:** `ACCEPTED` (`OD-7.5`, `RF-3`)
- **Decision:** `--base-path` is removed once before routing, so the policy table does not change. The session cookie keeps the `__Host-` prefix and `Path=/`, with an optional instance suffix. The Web UI gains relative URLs and a manifest, but no service worker; the CSP gains `manifest-src 'self'` (amends ADR-029). Hand-off goes through the local daemon over verified HTTPS (platform trust store or `PinnedLeafCertVerifier`), and sends headers only with `send_headers: true`.
- **Rejected:** nested router, `__Secure-` cookie with a path, service worker, plaintext or unverified remotes.

### ADR-039: Provenance, Distribution and Phase 7 Size Budget
- **Status:** `ACCEPTED` (`OD-7.6`, `RF-4`)
- **Decision:** minisign checks use the locked `aws-lc-rs` and `blake2` with user-approved keys. Receipts are signed with a per-installation key. `release.yml` generates package-manager files and publishes nothing. The container base becomes digest-pinned `gcr.io/distroless/base-nossl-debian13:nonroot` plus `libgcc_s.so.1` and `libz.so.1` (amends ADR-031), after spike `S7.5`.
- **Budgets:** image `<= 60,000,000 B` (unchanged); `arm64` growth in Phase 7 `<= 1,500,000 B` (raised from `1,150,000 B` after `M7.5`); installers `< 20,000,000 B` with at most `1,000,000 B` growth in Phase 7 (replaces the `0.05 MB` limit of ADR-033 for this phase); other ADR-033 limits unchanged.
- **Evidence `[EMP]`:** the new base is 11,803,047 B smaller on `arm64` after both libraries are copied back.

### ADR-040: Product Identity, Bundled Font and Phase 8 Size Budget
- **Status:** `ACCEPTED` (`R-8.1`–`R-8.5`)
- **Decision:** the product is named Downdeck. All identifiers changed once, before the first release, without migration or aliases. Reverse-DNS identifiers start with `io.github.mfayize.downdeck`, because the project owns no domain. A CI guard refuses former names. Desktop and Web bundle one Latin subset of `Manrope` (OFL-1.1, `<= 40,000 B`); the extension uses system fonts. Desktop verifies receipts by running its bundled daemon once, so it links no signature library.
- **Budgets:** installers `< 20,000,000 B` with at most `320,000 B` growth over Phase 7 (replaces the Phase 7 limit of ADR-039); `arm64` image `<= 49,000,000 B` (was `48,504,871 B`; the bundled font, icons and licences need the space); all other limits unchanged; no Rust crate added.
- **Amendment for version 0.1.0 (2026-12-26, decided by the owner):** at most `850,000 B` growth over Phase 7 instead of `320,000 B`. The redesign, the helpers and the browser extension inside the application need the space; the largest growth measured was `810,902 B` (the macOS installer for Intel processors). The limit of `20,000,000 B` for each installer stays.
- **Consequences:** data, keys, plugins and receipts of development builds are not accepted. Decisions of earlier ADRs stay in force under the new names.

> ADR-017…ADR-026 (Phases 4–5) are recorded in the archived OpenSpec change designs (`openspec/changes/archive/*-phase-4-*`, `*-phase-5-multi-protocol`).

---

## 3. Security Advisory & Supply-Chain Baseline (Verified & Expanded)

| Advisory ID | Severity | Affected Component | Verified Root Cause | Mandatory Mitigation in `Downdeck` |
| :--- | :--- | :--- | :--- | :--- |
| **`RUSTSEC-2026-0459`** (`CVE-2026-119375`) | High | `libsqlite3-sys < 0.39.0` (`rusqlite <= 0.40`, SQLite `< 3.54.0`) | Uninitialized page-cache memory read on mismatched DB/WAL page sizes | Pin `rusqlite >= 0.44.0` (`libsqlite3-sys 0.41.0`, SQLite `3.55.0`) + `cargo-audit` CI gate. |
| **`RUSTSEC-2026-0346`** (`CVE-2026-123609`) & **`RUSTSEC-2026-0349`** | Medium / Low | `rustls < 0.23.46` | `Debug` impl on client session values leaked TLS master secret/resumption PSK; unauthenticated `ServerHello` could drop PQ/hybrid groups | Pin `rustls >= 0.23.49`, never log raw TLS session structs, enforce `cargo-audit` CI gate. |
| **`CVE-2026-58052`** | High | 7-Zip `<= 26.02` (RAR5 extraction) | Crafted NTFS ADS record `:Zone.Identifier:$DATA` / `::$DATA` bypassed exact-name MOTW protection, overwriting `Zone.Identifier` | Phase 4 archive extractor MUST reject any entry containing `:` / ADS stream specifiers and unconditionally re-apply OS MOTW to every extracted file. |
| **`CVE-2026-64684`** | High | `rmcp < 2.1.0` (via `reqwest` redirects) | Unmarked custom auth headers leaked across cross-origin 307/308 redirects | Disable auto-redirects; manual per-hop redirect loop in `dm-net` stripping `Authorization`/`Cookie`/`Proxy-Authorization` & custom sensitive headers on origin change. |
| **`CVE-2026-42184`** | High (8.8) | `tauri < 2.10.3` / `< 2.11.1` (Windows/Android) | `is_local_url()` origin confusion allowing remote `<scheme>.attacker.tld` to invoke local IPC | Pin `tauri >= 2.13.1` + block all external navigations via `on_navigation` / `limitNavigationsToAppBoundDomains`. |
| **`CVE-2026-95626`** | High (8.3) | `tauri` core CSP configuration | CSP nonce bypass when `data:` or `blob:` is allowed in `script-src` | Pin `tauri >= 2.13.1` + strict CSP explicitly forbidding `data:` and `blob:` in `script-src`. |
| **`CVE-2026-95627`** | High (7.7) | `tauri-plugin-dialog` | XSS-driven recursive FS scope expansion via OS file/folder picker | Do **not** grant frontend `tauri-plugin-fs` write scopes; pass selected paths to `dm-daemon` for strict canonicalization & policy validation. |
| **`CVE-2026-95623`** | Medium | `tauri-plugin-http < 2.7.0` | Scope allowlist validated only on initial URL, bypassed via 3xx redirects (SSRF) | Do **not** include `tauri-plugin-http`; all network egress flows through `dm-daemon` with per-hop SSRF + connect-time IP checks. |
| **`CVE-2026-95624`** & **`CVE-2026-95625`** | High | `tauri-plugin-updater < 2.12.0` | Frontend-controlled `allowDowngrades` flag & manifest version signature binding weakness | Pin `tauri-plugin-updater >= 2.12.0` (Phase 2), disable frontend downgrade control, verify signed manifests strictly in Rust backend. |
