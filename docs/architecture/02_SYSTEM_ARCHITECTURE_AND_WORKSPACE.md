# 02 — System Architecture & Rust Workspace Layout

**Status:** Stage 0B Approved (Patched & Locked for Stage 0C)  
**Project:** `Downdeck` (`MIT OR Apache-2.0`, Rust `edition = "2024"`, MSRV `1.95`)  
**Repository Root:** `E:\Projects\Works\Open Source\Downdeck\`

---

## 1. Architectural Philosophy

`Downdeck` is built as a **daemon-first, strictly acyclic, layered Rust system** governed by four core principles:
1. **Pure Domain Core (`dm-core`):** Download state transitions, adaptive concurrency math, segment splitting, routing rules, and filename sanitization have **zero** dependencies on Tokio networking, SQLite, HTTP crates, or OS FFI—making them deterministically unit- and property-testable (`proptest`) at microsecond speed.
2. **Thin Clients, Single Source of Truth:** CLI, Tauri Desktop App, Browser Native Messaging shim, and Remote Web UI never touch `.ddpart` files, SQLite, or download sockets directly. Every mutation and query flows through `dm-daemon`'s versioned local IPC API (`dm-protocol`).
3. **Explicit OS-Abstraction Boundary (`dm-platform`):** All `unsafe` FFI and OS-conditional logic (Windows Named Pipe SID DACLs, Win32/POSIX MOTW, positioned writes, filesystem capability probing, NIC binding, portable path resolution) is isolated in one audited crate.
4. **Phase 2–6 Extensibility Without Core Rewrites:** Future protocols (BitTorrent, SFTP, S3, Hugging Face), sidecars (`yt-dlp`, `FFmpeg`), post-processors (auto-extract, hooks), and WASM plugins snap onto trait boundaries defined in Phase 0/1.

---

## 2. 14-Layer System Architecture (Strictly Acyclic)

Dependency direction is strictly **top-down** (higher layers depend on lower layers or trait abstractions; lower layers never depend on higher layers).

| Layer | Responsibility | Primary Crate(s) | Phase |
| :---: | :--- | :--- | :---: |
| **L14** | **Presentation & External Clients:** Desktop UI (Tauri v2), Browser Extension (WXT), CLI/TUI, Remote Web UI | `dm-cli`, `apps/desktop`, `apps/extension`, `apps/web` | P1–P6 |
| **L13** | **Local & Remote Client SDK:** Typed HTTP + WebSocket client over UDS / Named Pipe / HTTPS | `dm-ipc` (`client` feature) | P1, P6 |
| **L12** | **Daemon Runtime & Process Lifecycle:** Single-instance lock, signal handling, daemon bootstrap, token rotation, graceful drain | `dm-daemon` | P1 |
| **L11** | **IPC Server & Event Fan-Out:** `axum` HTTP/WS router, auth middleware, rate-throttled live segment telemetry stream | `dm-ipc` (`server` feature) | P1 |
| **L10** | **Orchestration & Queue Manager:** Multi-download scheduler, global/per-host bandwidth limits, adaptive RTT/bufferbloat throttle, deduplication, Smart Refresh coordinator | `dm-core` + `dm-daemon` | P1–P4 |
| **L9** | **Post-Processing & Security Pipeline:** Checksum verification (BLAKE3/SHA-256/512/MD5), MOTW tagging, safe auto-extraction, user hooks, opt-in AV / hash-only VT | `dm-core` traits + `dm-storage` + Phase 4 adapters | P1, P4 |
| **L8** | **Plugin Sandbox Host:** Capability-gated WASM plugin host (extractors, cloud resolvers, post-hooks) with fuel/memory bounds | `PluginHost` trait (P1) -> `dm-plugins` (P6) | P6 |
| **L7** | **Smart Routing & Filename Engine:** Rule matching (`domain + MIME + size + regex`), safe template expansion, OS-reserved filename sanitization | `dm-core` | P1–P2 |
| **L6** | **Download Engine & Adaptive Scheduler:** State machine, AIMD throughput-delta concurrency controller, dynamic in-half splitting, tail hedging, priority classes (`Normal`/`Sequential`/`HeadTail`) | `dm-core` | P1 |
| **L5** | **Protocol Drivers:** `HttpDriver` (H1.1/H2/H3), future `BitTorrentDriver`, `SftpDriver`, `ObjectStoreDriver`, `MediaSidecarDriver` | `dm-net` (P1), Phase 4–5 crates | P1, P4–P5 |
| **L4** | **Secure Network Transport & DNS:** Custom `HyperConnector` (connect-time IP/SSRF check, HTTP CONNECT + `fast-socks5`), manual per-hop redirects, `rustls`/`aws-lc-rs`, `quinn`/`h3` circuit breaker, `DnsResolver` | `dm-net` | P1, P5 |
| **L3** | **Storage & Coalesced Disk I/O:** Bounded per-download write-back ring buffer (`bytes::Bytes`), aligned positioned writer threads, block BLAKE3 hasher, `O(1)` atomic completion rename | `dm-storage` | P1 |
| **L2** | **Durable Metadata & Permanent History:** SQLite WAL (`rusqlite 0.44+`), single-writer actor (`BEGIN IMMEDIATE`), read pool, FTS5 search, crash-recovery reconciliation | `dm-db` | P1 |
| **L1** | **Wire Contracts & OS Platform Primitives:** Versioned IPC DTOs (`dm-protocol`), OS abstractions (`dm-platform`: UDS/Named Pipe ACLs, FS probing, MOTW, NIC binding, portable dirs) | `dm-protocol`, `dm-platform` | P1 |

```mermaid
flowchart TB
    subgraph Clients["L14 — Clients"]
        CLI["dm-cli (P1)"]
        DESKTOP["apps/desktop — Tauri v2 (P2)"]
        EXT["apps/extension — WXT MV3 extension (P3)"]
        NATIVE["dm-native-host → downdeck-native-host — Native Messaging shim (P3)"]
        WEB["apps/web — Remote Web UI (P6)"]
    end

    subgraph IPC["L11–L13 — IPC & Daemon Shell"]
        CLIENTSDK["dm-ipc (client)"]
        DAEMON["dm-daemon (lifecycle + orchestration)"]
        SERVERIPC["dm-ipc (server — axum UDS / Named Pipe)"]
    end

    subgraph Engine["L6–L10 — Pure Domain Core"]
        CORE["dm-core (state machine, AIMD scheduler, routing, traits)"]
    end

    subgraph Adapters["L2–L5 — Concrete I/O & Protocol Adapters"]
        NET["dm-net (hyper, rustls/aws-lc-rs, quinn/h3, fast-socks5)"]
        STORAGE["dm-storage (ring buffer, positioned writer, BLAKE3/SHA, MOTW)"]
        DB["dm-db (rusqlite 0.44+ WAL actor, FTS5, migrations)"]
        FUTURE["Future Adapters: dm-media (P4), dm-bt/dm-cloud (P5), dm-plugins (P6)"]
    end

    subgraph Foundation["L1 — Shared Contracts & OS Primitives"]
        PROTO["dm-protocol (versioned DTOs, events, errors)"]
        PLAT["dm-platform (Windows/macOS/Linux FFI, ACLs, FS probe, MOTW, NIC, paths)"]
    end

    CLI --> CLIENTSDK
    DESKTOP --> CLIENTSDK
    EXT -- "Native Messaging (stdio, browser-mediated origin check)" --> NATIVE
    NATIVE --> CLIENTSDK
    WEB --> SERVERIPC
    CLIENTSDK --> SERVERIPC

    SERVERIPC --> DAEMON
    DAEMON --> CORE
    DAEMON --> NET
    DAEMON --> STORAGE
    DAEMON --> DB
    DAEMON -.-> FUTURE

    NET --> CORE
    STORAGE --> CORE
    DB --> CORE
    FUTURE -.-> CORE

    NET --> PLAT
    STORAGE --> PLAT
    DB --> PLAT
    SERVERIPC --> PLAT
    CLIENTSDK --> PLAT

    SERVERIPC --> PROTO
    CLIENTSDK --> PROTO
    DAEMON --> PROTO
    CORE --> PROTO
```

---

## 3. Cargo Workspace & Crate Dependency Boundaries

### 3.1 Proposed Repository Layout (`E:\Projects\Works\Open Source\Downdeck\`)

```text
Downdeck/
├── Cargo.toml                    # Workspace manifest (edition = "2024", rust-version = "1.95")
├── deny.toml                     # cargo-deny license, advisory & duplicate-crate policy (bans `ring`)
├── docs/
│   └── architecture/             # Tier 1 foundational architecture docs (01..09)
├── openspec/                     # Tier 2 executable OpenSpec specs & proposals (Stage 0D+)
├── crates/
│   ├── dm-protocol/              # Zero-I/O wire DTOs, API v1 types, Event enums, Error codes
│   ├── dm-platform/              # Isolated OS primitives (positioned I/O, FS probe, MOTW, IPC ACLs, NIC, portable paths)
│   ├── dm-core/                  # Pure domain logic: state machine, adaptive segmenter, router, sanitizer, traits
│   ├── dm-net/                   # HttpTransport (hyper + rustls/aws-lc-rs + fast-socks5 + isolated quinn/h3)
│   ├── dm-storage/               # Bounded coalescing write-back buffer, positioned writer pool, BLAKE3/SHA verifier
│   ├── dm-db/                    # SQLite WAL single-writer actor, read pool, FTS5, migrations, relocation checker
│   ├── dm-ipc/                   # Feature-gated (`server` / `client`) axum UDS/NamedPipe server & hyper/WS client
│   ├── dm-daemon/                # Binary (`downdeck-daemon`) + library wiring dm-core, dm-net, dm-storage, dm-db, dm-ipc
│   ├── dm-cli/                   # Thin CLI binary (`downdeck`) depending ONLY on dm-protocol + dm-ipc(client) + clap (+ dm-native-host lib for `downdeck native-host`)
│   ├── dm-native-host/           # (Phase 3, 10th crate) lib + `downdeck-native-host` bin: Native Messaging framing/protocol/sanitizer/registrar
│   └── dm-plugins/               # (Phase 6, 13th crate) PluginHost impl + `downdeck-plugin-host` bin (wasmi, out-of-process; NEVER in desktop/default daemon)
├── benches/                      # Reproducible local mock-server benchmark suite (Phase 1)
├── fuzz/                         # cargo-fuzz targets (URL, Content-Disposition, Range, templates, Metalink)
└── apps/                         # Clients: desktop/ (Phase 2, own Cargo workspace + npm), extension/ (Phase 3, own npm lockfile, NO Rust), web/ (Phase 6, own npm lockfile, NO Rust; embedded into the daemon behind feature `web-ui`)
packaging/                    # (Phase 6) systemd unit templates; Dockerfile at repo root (digest-pinned distroless)
```

### 3.2 Crate Boundary & Acyclicity Invariants (Enforced in CI)

| Crate | Allowed Internal Dependencies | Explicitly Forbidden Dependencies | Rationale |
| :--- | :--- | :--- | :--- |
| `dm-protocol` | *(none)* | `tokio`, `hyper`, `rusqlite`, `windows-sys` | Keeps wire types ultra-light for CLI, Tauri bridge, and WASM/Native Messaging shims. |
| `dm-platform` | `dm-protocol` (errors only) | `hyper`, `rusqlite`, `axum`, `dm-core` | Isolates `unsafe` OS FFI so security audits focus on one small crate. |
| `dm-core` | `dm-protocol` | `tokio::net`, `hyper`, `rusqlite`, `axum`, `windows-sys`, `std::fs` (direct I/O) | Pure deterministic domain logic; runs thousands of `proptest` state-machine cases in milliseconds. |
| `dm-net` | `dm-protocol`, `dm-core`, `dm-platform` | `rusqlite`, `axum`, `dm-storage`, `dm-db` | Independent network stack; testable against local mock servers without DB/disk. |
| `dm-storage` | `dm-protocol`, `dm-core`, `dm-platform` | `hyper`, `quinn`, `rusqlite`, `axum` | Independent disk/hashing subsystem; testable with fault-injection storage harnesses. |
| `dm-db` | `dm-protocol`, `dm-core`, `dm-platform` | `hyper`, `quinn`, `axum`, `dm-net` | Independent SQLite WAL/FTS5 persistence layer; fast incremental rebuilds. |
| `dm-ipc` | `dm-protocol`, `dm-platform` | `rusqlite`, `quinn`, `dm-storage`, `dm-db` | Separates transport/auth/framing from daemon business logic; `client` feature omits `axum`. |
| `dm-daemon` | All `dm-*` crates | UI crates (`tauri`) | Composition root wiring adapters to `dm-core`; keeps headless daemon idle RSS `< 25 MB`. |
| `dm-cli` | `dm-protocol`, `dm-ipc` (`client`), `dm-platform` (paths), `dm-native-host` (registrar lib, Phase 3) | `rusqlite`, `axum`, `quinn`, `dm-core`, `dm-db` | Tiny, fast-starting CLI binary (`< 5 MB`) with zero database or server bloat.
| `dm-native-host` *(Phase 3)* | `dm-protocol`, `dm-ipc` (`client`), `dm-platform` | `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `rustls`, `axum`, `clap`, `tauri`, `dm-core`, `dm-db`, `dm-net`, `dm-storage` | Native Messaging shim (`downdeck-native-host`, `~1 MB`): strict length-prefixed JSON framing, closed typed protocol, header/URL sanitizer, caller verification, and the opt-in browser registrar. Measured prototype: `987,136 B`, 139 crates, 0 forbidden crates on all 6 Tier-1 targets. Also an *allowed* dependency of `dm-cli` and `apps/desktop` (registrar), never of `dm-daemon`. |
| `dm-plugins` *(Phase 6, 13th crate)* | Without features: `wasmi 2.0.6`, `serde`, `serde_json`, `sha2`, `base64`. Feature `supervisor` adds `dm-net`, `dm-platform`, `aws-lc-rs` (Ed25519), `tokio`, `tokio-util`, `url` | `ring`, `reqwest`, `openssl`, `openssl-sys`, `native-tls`, `rusqlite`, `axum`, `clap`, `tauri`, `dm-storage`, `dm-db` (and `dm-net` in the sandbox binary); **and no crate listed in this table other than `dm-daemon` (feature `plugins`, default off) may depend on it** | Out-of-process WASM plugin host (`downdeck-plugin-host`, `<= 4 MB`): enforced `wasmi` limits, fuel/memory caps, zero WASI, framed-stdio protocol v1, signed plugins. `wasmi`/`dm-plugins` must be absent from `dm-core`, `dm-cli`, `dm-native-host`, `downdeck-desktop` and default `downdeck-daemon` trees (CI). |

---

### 3.3 Phase 6 Additions (Remote Daemon, Web UI, Plugin Host)

- **Remote listener:** `dm-ipc` feature `remote` adds a TLS `Listener` + remote auth/scope layer in front of the *same* `build_router` handlers; `dm-daemon` exposes it through `--listen-remote` (default off; a default daemon opens no TCP socket). The local IPC middleware stack is unchanged (file token, reject any `Origin`).
- **`apps/web`:** Svelte 5 / Vite 8 client with its own lockfile, embedded into the daemon via `include_bytes!` behind feature `web-ui` (default off), served same-origin with a strict CSP.
- **`downdeck-plugin-host`:** separate process (13th crate `dm-plugins`); never linked into `downdeck-desktop` or the default `downdeck-daemon`.
- **Size/boundary budget (ADR-033):** default daemon `<= 23.0 MB`, remote+web daemon `<= 24.0 MB`, `downdeck` (tui+remote) `<= 8.0 MB`, plugin host `<= 4.0 MB`, OCI image `<= 100 MB`, Desktop installers `< 20 MB` unchanged.

## 4. Core Architectural Trait Boundaries (Phase 1 Contracts & Phase 2–6 Hooks)

All traits live in `dm-core::traits` (using native Rust 2024 async traits / `Pin<Box<dyn Future>>` for `dyn`-compatibility where dynamic dispatch is needed).

### 4.1 `DnsResolver` (Phase 1 System DNS -> Phase 5 `hickory-resolver` DoH)
- **Contract:** `async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, NetError>`
- **Security Role:** Returns validated IP addresses consumed directly by `HyperConnector` so **connect-time IP validation** blocks private/loopback/link-local/cloud-metadata IPs on the exact socket address connected (eliminating TOCTOU DNS rebinding).

### 4.2 `HttpTransport` (Phase 1 `HyperH1H2Driver` + `QuinnH3Driver`)
- **Contract:**
  - `async fn probe(&self, req: ProbeRequest) -> Result<ProbeResponse, NetError>` (HEAD / 1-byte Range probe returning resolved final URL after manual redirects, `Content-Length`, `Accept-Ranges`, `ETag`, `Last-Modified`, `Content-Disposition`, negotiated `HttpVersion`, `Alt-Svc`).
  - `async fn open_range_stream(&self, req: RangeRequest, cancel: CancellationToken) -> Result<ByteStream, NetError>` (returns stream of `Bytes` chunks + transport metadata such as TTFB, negotiated protocol, and rate-limit headers `Retry-After`).
- **Guarantee:** Every implementation enforces manual per-hop redirects, SSRF IP checks, proxy routing, and timeouts.

### 4.3 `ProtocolDriver` (Phase 1 `HttpProtocolDriver` -> Phase 4 Media -> Phase 5 BitTorrent/SFTP/S3/HF/Metalink)
- **Contract:**
  - `fn schemes(&self) -> &'static [&'static str]` (e.g., `["http", "https"]`, later `["magnet", "torrent"]`, `["sftp"]`, `["s3", "hf"]`).
  - `async fn inspect(&self, target: &DownloadTarget, ctx: &DriverContext) -> Result<ResourceMetadata, CoreError>`
  - `async fn start(&self, task: DownloadTaskHandle, storage: Arc<dyn StorageBackend>, events: Arc<dyn EventBus>, cancel: CancellationToken) -> Result<CompletionReport, CoreError>`
- **Why this prevents Phase 5 rewrites:** `dm-daemon` schedules downloads through `ProtocolDriverRegistry`. Adding BitTorrent (`librqbit`) or Multi-Mirror Metalink in Phase 5 registers a new driver without altering queue management, persistence, IPC, or UI contracts.

### 4.4 `StorageBackend` (Phase 1 `CoalescedPositionedStorage` -> Optional Linux `io_uring` Backend)
- **Contract:**
  - `async fn prepare(&self, spec: FileAllocationSpec) -> Result<PreparedFileHandle, StorageError>` (probes FS, checks FAT32 4 GiB limit & free disk space, creates `.ddpart`).
  - `async fn write_chunk(&self, handle: &PreparedFileHandle, segment_id: u32, offset: u64, data: Bytes) -> Result<(), StorageError>` (enqueues into bounded per-download write-back ring buffer with backpressure).
  - `async fn flush_and_sync(&self, handle: &PreparedFileHandle) -> Result<Vec<VerifiedBlockHash>, StorageError>` (flushes coalesced blocks, calls `sync_data()`, returns completed 1 MiB BLAKE3 block hashes for DB checkpoint).
  - `async fn verify_block(&self, handle: &PreparedFileHandle, block_index: u64, expected_blake3: [u8; 32]) -> Result<bool, StorageError>` (used during crash recovery & Smart Refresh validation).
  - `async fn finalize(&self, handle: PreparedFileHandle, final_path: &Path, motw: &OriginMetadata) -> Result<FinalizedFile, StorageError>` (`sync_data()` -> apply OS MOTW -> atomic same-volume rename -> parent dir sync on Unix).

### 4.5 `IntegrityVerifier` (Phase 1 Local Hash -> Phase 4 Sibling Checksum & Opt-In AV/VT)
- **Contract:** Computes/verifies `BLAKE3`, `SHA-256`, `SHA-512`, or `MD5` against expected digests; Phase 4 extends with sibling `.sha256`/`SHA256SUMS` fetcher and opt-in hash-only lookup / local AV CLI scanner.

### 4.6 `MetadataStore` (Phase 1 `SqliteStore` in `dm-db`)
- **Contract:** Async command interface backed by the single-writer actor + read pool: CRUD for downloads, atomic segment + block-hash checkpoints, FTS5 search, routing rules, per-host policy memory, and relocation status updates.

### 4.7 `EventBus` (Phase 1 Bounded Broadcast + Coalescer -> IPC WebSocket & Future Plugins)
- **Contract:** Emits structured `DownloadEvent`s (`StateChanged`, `ProgressTick`, `SegmentMapSnapshot`, `SmartRefreshRequired`, `Completed`, `Error`). Progress events are coalesced on a configurable cadence (default `100 ms` / 10 Hz, max `60 Hz` for focused detail view) so UI clients never drown in per-packet updates.

### 4.8 `SmartRouter`, `PostProcessor`, and `PluginHost` (Phase 1 Stubs/Rules -> Phases 2, 4, 6)
- **`SmartRouter`:** Evaluates `(url, mime, size, filename)` against ordered rules to compute `(destination_dir, rendered_filename, category, priority_class)` and passes results through `dm-core::sanitize::sanitize_relative_path`.
- **`PostProcessor`:** Ordered async pipeline executed after `finalize()` (Phase 1: checksum verification; Phase 4: safe auto-extraction, FFmpeg remux, webhooks/commands).
- **`PluginHost` (Phase 6 boundary):** Capability-typed trait (`PluginCapabilities { allowed_hosts, read_only_paths, max_memory_bytes, max_fuel }`) so WASM plugins can register extractors or post-hooks without raw ambient OS access. **Phase 6 realization (ADR-032):** `crates/dm-plugins` defines its own manifest and capability types and executes plugins in a **separate process** (`downdeck-plugin-host`, `wasmi 2.0.6`, `EnforcedLimits::strict()`, fuel + `StoreLimits`, zero WASI) reached over `dm-native-host`-grade framed stdio; the daemon links only the supervisor half behind the default-off feature `plugins`. The Phase 1 `dm-core` trait is not implemented or used by it.

---

## 5. `dm-platform` OS Abstraction Matrix

All OS-divergent logic is isolated in `crates/dm-platform/src/{windows,macos,linux}.rs`:

| Capability | Windows 10/11 (`x64`, `ARM64`) | macOS 13+ (`ARM64`, `x64`) | Linux (`x64`, `ARM64`) |
| :--- | :--- | :--- | :--- |
| **Positioned File Writes** | `std::os::windows::fs::FileExt::seek_write` (serialized per file handle to avoid shared offset mutation) | `std::os::unix::fs::FileExt::write_all_at` (`pwrite`) | `std::os::unix::fs::FileExt::write_all_at` (`pwrite`; opt-in `io_uring` slot) |
| **FS Capability Probe** | `GetVolumeInformationW` (`NTFS` / `ReFS` / `exFAT` / `FAT32`) + `GetDiskFreeSpaceExW` | `statfs` (`f_fstypename`: `apfs`, `exfat`, `msdos`) | `statfs` (`f_type`: `ext4`, `btrfs`, `xfs`, `exfat`, `msdos`, `tmpfs`) |
| **Pre-allocation / Sparse** | Unprivileged `FSCTL_SET_SPARSE` (`SetSparse = TRUE`) + `SetEndOfFile` (`File::set_len`) during download, then best-effort `FSCTL_SET_SPARSE` (`SetSparse = FALSE`) on finalization *(never `SetFileValidData`, which requires admin `SE_MANAGE_VOLUME_NAME` and exposes uninitialized disk sectors)*; lazy growth on exFAT | `fcntl(F_PREALLOCATE)` (`F_ALLOCATEALL` fallback `F_ALLOCATECONTIG`) on APFS; lazy on exFAT | `fallocate(0, 0, len)` on ext4/XFS/Btrfs; lazy on exFAT |
| **OS Mark-of-the-Web (MOTW)** | NTFS Alternate Data Stream `<file>:Zone.Identifier` (`ZoneId=3`, `ReferrerUrl`, `HostUrl` sanitized + CRLF-stripped) | `setxattr("com.apple.quarantine", "0081;<unix_ts_hex>;Downdeck;")` (strictly omitting `0x0040` user-approved bit) + optional `com.apple.metadata:kMDItemWhereFroms` plist | `setxattr("user.xdg.origin.url", ...)` & `user.xdg.referrer.url` (best-effort if FS supports xattrs) |
| **Local IPC Endpoint & ACL** | Named Pipe `\\.\pipe\downdeck-<user-sid>-<mode-hash>` with SDDL DACL `D:(A;;GA;;;<USER_SID>)` (`windows-sys`, RAII `LocalFree` guards) | UDS `$XDG_RUNTIME_DIR` / `~/Library/Application Support/downdeck/run/daemon.sock` (`0700` dir, `0600` sock) | UDS `$XDG_RUNTIME_DIR/downdeck/daemon.sock` (`0700` dir, `0600` sock) |
| **NIC Binding (Phase 5)** | `IP_UNICAST_IF` / `IPV6_UNICAST_IF` (`windows-sys`) or adapter local IP `bind()` | `IP_BOUND_IF` / `IPV6_BOUND_IF` (`socket2::bind_device_by_index_v4`/`v6`) | `SO_BINDTODEVICE` (`socket2::bind_device`) |
| **Portable Mode Detection** | Presence of `.portable` marker next to executable or `--portable <dir>` -> `./data/` | Same (`./data/` for daemon/DB/config; macOS WKWebView cache caveat documented) | Same (`./data/`) |
| **Single-Instance Lock** | Advisory lockfile with `LOCKFILE_EXCLUSIVE_LOCK \| LOCKFILE_FAIL_IMMEDIATELY` | `flock(LOCK_EX \| LOCK_NB)` on `daemon.lock` | `flock(LOCK_EX \| LOCK_NB)` on `daemon.lock` |
