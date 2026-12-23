# 04 — Core Download Engine Design

**Status:** Stage 0B Approved (Patched & Locked for Stage 0C)  
**Crates Covered:** `dm-core`, `dm-net`, `dm-storage`, `dm-platform`  
**SLO Targets:** Saturate `>= 1 Gbps` (`>= 125 MB/s`), per-download write buffer `<= 16 MB` default (`<= 32 MB` max), `O(1)` atomic rename, `0` silent byte corruption, `<= 8–16 MB` uncheckpointed crash window.

---

## 1. Secure Networking Layer (`dm-net`)

### 1.1 Custom `HyperConnector` (Connect-Time SSRF Defense, Proxies & Socket Tuning)
Instead of relying on `reqwest`'s opaque connection pool, `dm-net` implements a custom Tower/Hyper connector (`SecureConnector`) executing this exact pipeline before any bytes leave the host:

1. **Scheme & Target Validation:** Only `http` and `https` schemes are accepted by `HttpTransport`. Reject embedded credentials in URLs unless explicitly parsed into a redacted `Credential` struct (never logged).
2. **Proxy Resolution (Per-Download > Per-Domain > Global > Direct):**
   - **Direct:** Resolve host via `DnsResolver` (Phase 1: Tokio system DNS; Phase 5: pluggable `hickory-resolver` DoH).
   - **HTTP / HTTPS Proxy:** Connect to validated proxy endpoint, issue HTTP `CONNECT host:port` for HTTPS targets (sending `Proxy-Authorization` only to the proxy, never to origin).
   - **SOCKS5 / SOCKS5h (`fast-socks5 1.0.0`, `#![forbid(unsafe_code)]`):** Support No-Auth and RFC 1929 Username/Password. In `socks5h://` mode (default for privacy), send the domain `ATYP=0x03` to the proxy so local DNS never leaks target hostnames.
3. **Connect-Time & Proxy-Mode IP Validation (Anti-SSRF & Anti-DNS-Rebinding):**
   - **Direct Mode:** Inspect **every** resolved `SocketAddr` *after* DNS resolution and *immediately before* `socket2::Socket::connect()`. Unless the user explicitly sets `--allow-private-network` (e.g., for local NAS/LAN servers), reject loopback (`127.0.0.0/8`, `::1`), RFC 1918 private ranges (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), link-local / cloud metadata (`169.254.0.0/16`, `fe80::/10`), CGNAT (`100.64.0.0/10`), ULA (`fc00::/7`), unspecified (`0.0.0.0`, `::`), multicast, and IPv4-mapped IPv6 equivalents (`::ffff:127.0.0.1`, `::ffff:169.254.169.254`). Connect directly to the validated `SocketAddr` (never re-resolve) to eliminate TOCTOU DNS-rebinding windows.
   - **Proxy Mode Distinction:** Explicitly **allow** user-configured proxy endpoints residing on `127.0.0.1` / `::1` / LAN (e.g., local Tor, Clash, Sing-Box, corporate/VPN proxies), while **still blocking** literal loopback/private/link-local/metadata IP hostnames and `localhost` / `*.localhost` in target URLs and redirect `Location` headers routed through proxies unless `--allow-private-network` is set.
4. **Socket Tuning & Phase 5 NIC Binding (`socket2 >= 0.6.3`):**
   - Set `TCP_NODELAY = true`, TCP keepalive (`30 s` idle, `10 s` interval), and OS-appropriate receive buffers.
   - Invoke `dm_platform::net::bind_interface(&socket, &nic_opt)` when configured (Phase 5: `SO_BINDTODEVICE` on Linux, `IP_BOUND_IF`/`IPV6_BOUND_IF` on macOS, `IP_UNICAST_IF`/adapter-IP bind on Windows).
5. **TLS Layer (`hyper-rustls 0.27.10` + `rustls >= 0.23.49` + `aws-lc-rs` + `rustls-platform-verifier 0.7.1`):**
   - Strictly enforce TLS 1.2/1.3 certificate & hostname verification against OS trust stores; ALPN `["h2", "http/1.1"]`; zero `ring` dependency; zero TLS-verification bypasses.

### 1.2 Manual Per-Hop Redirect State Machine
Automatic HTTP client redirection is **permanently disabled**. Every probe and range request passes through `dm_net::redirect::execute_with_redirects`:
- **Hop Budget:** Hard maximum of `10` redirects (loop detection rejects revisiting an identical `(method, normalized_url)`).
- **Per-Hop Security Validation:** Every `Location` target is resolved against the current hop URI, checked for allowed schemes (`http`/`https` only—never `file://` or `ftp://`), and subjected to full **connect-time IP / SSRF validation** (preventing redirect-to-localhost/metadata bypasses like `CVE-2026-95623`).
- **Cross-Origin Sensitive Header Stripping (`CVE-2026-64684` Mitigation):** Compare `(scheme, host, port)` of the previous hop vs the next hop. On **any** origin change—including `https` -> `http` downgrade—unconditionally strip:
  - `Authorization`, `Proxy-Authorization`, `Cookie`, `X-Api-Key`, and any caller-flagged `SensitiveHeader`.
  - Downgrade from `https://` to `http://` is blocked by default unless explicitly permitted by user policy.
- **Method & Range Preservation:** `301`/`302`/`303` convert non-HEAD/GET to GET; `307`/`308` preserve method; `Range` and `If-Range` headers are preserved across valid redirects.
- **Host-Limited Requests (`M7.4a`):** `SecureHttpTransport::confined_to(AllowedHosts)` returns a handle that shares every pool, limit and policy of the original but refuses any URL whose host is not an exact match of the list. The check runs on the initial URL and on every redirect target, **before** name resolution, so a refused host is never looked up or contacted. The daemon runs each job that has `allowed_hosts` through such a handle, and stores the list with the job, so a restart or a URL refresh cannot widen it.

### 1.3 HTTP/3 (`Alt-Svc`) & Happy Eyeballs Fallback Circuit Breaker
- **Default Transport:** `HyperH1H2Driver` (`HTTP/2` via ALPN, falling back seamlessly to `HTTP/1.1` when server does not advertise `h2` or when per-stream HTTP/2 window caps underperform parallel TCP streams).
- **Isolated HTTP/3 Driver (`QuinnH3Driver`):** Enabled when `http3_mode = Auto | Prefer` and either:
  - The host's cached `Alt-Svc: h3=":443"` entry is valid and not circuit-broken, OR
  - The user opted into H3 probing for that host.
- **Happy Eyeballs Stagger (`H3 -> H2 -> H1.1`):** When attempting H3 on a host without a recent verified H3 success, launch QUIC handshake (`quinn 0.11.12` + `h3 0.0.9` + `h3-quinn 0.0.12`) and start a `250 ms` timer. If QUIC does not complete within `250 ms` (e.g., UDP/443 firewalled) or returns a QUIC/H3 transport error, immediately connect via `HyperH1H2Driver` and cancel the lagging handshake.
- **Host Circuit Breaker:** Any UDP blockage or `h3` protocol error marks `(host, port)` as `H3Disabled` in memory for `30 minutes` (reset on network-change event), guaranteeing zero repeated stalls.

### 1.4 Timeouts, Connection Reuse & Cancellation
- **Timeouts:** Connect `10 s`, TLS/QUIC handshake `10 s`, Time-to-First-Byte (TTFB) `20 s`, Per-Read Idle Stall `15 s`.
- **Connection Reuse:** Workers retain warm HTTP/1.1 keep-alive connections (or multiplexed HTTP/2/H3 streams) when picking up newly split segments on the same origin—eliminating repeat TCP/TLS handshakes just like IDM.
- **Global Speed Limit (`BandwidthPacer`, `M7.3`):** One pacer per daemon bounds the sum of all HTTP(S) downloads and native HLS/DASH streams. Metalink, BitTorrent, SFTP/FTP and `yt-dlp` transfers are **outside the current global pacer**: they neither wait for it nor count towards it.
- **Structured Cancellation:** Every download owns a root `tokio_util::sync::CancellationToken`; each segment worker holds a `child_token()`. Pausing, cancelling, or cancelling a losing hedged worker terminates in-flight socket reads instantaneously without leaked tasks.

---

## 2. Adaptive Segmentation & Priority Scheduler (`dm-core`)

`dm-core::scheduler` is a **pure state-machine + control-loop design** (deterministic, testable via simulated clocks).

### 2.1 Initial Probe & Non-Range Fallback
1. Issue a `Probe` request (`HEAD` first; if `405 Method Not Allowed` or `501`, fall back to `GET` with `Range: bytes=0-0` and close/drain cleanly).
2. Extract: `final_url`, `content_length: Option<u64>`, `accept_ranges: bool` (`Accept-Ranges: bytes` or `206` with valid `Content-Range: bytes 0-0/<total>`), `etag`, `last_modified`, `content_disposition`, `content_type`.
3. **Fallback Modes:**
   - If `content_length.is_none()` OR `!accept_ranges`: run in **Single-Stream Sequential Mode** (`max_workers = 1`, no splitting, `resumable = false` unless server later returns `Accept-Ranges: bytes` with stable `ETag`).
   - If `content_length < 2 MiB` (`2 * MIN_SPLIT_BYTES`): run with `1` connection (splitting tiny files adds latency).

### 2.2 Adaptive Concurrency Controller (Throughput-Delta + AIMD)

Let:
- `N` = current target worker count (`1 <= N <= host_cap`, default `host_cap = 8`, configurable `1..16`).
- `T_tick = 500 ms` telemetry sample interval; `T_epoch = 2.0 s` control decision epoch.
- `S_ewma` = exponentially weighted moving average aggregate throughput (`alpha = 0.30`).
- `RTT_ewma` = EWMA TTFB/chunk-response latency (`alpha = 0.25`); `RTT_base` = minimum observed RTT during initial probe.

**Control Algorithm:**
1. **Bootstrap:** Start at `N = 1`. Immediately upon confirming `accept_ranges && content_length >= 2 MiB`, ramp to `N = 2` (recording `S_prev` after first stable `2.0 s` epoch).
2. **Scale-Up Rule (Marginal Gain Probing):** At the end of each `2.0 s` epoch, increment `N = min(N + 1, host_cap)` **if and only if ALL hold**:
   - `cooldown_remaining == 0`
   - `S_ewma(k) >= 1.10 * S_ewma(k - 1)` *(at least `+10%` aggregate throughput gain from the previous scale-up)*
   - `errors_in_epoch == 0` *(no `429`, `503`, `403`, or socket resets)*
   - `RTT_ewma <= 1.50 * RTT_base` *(not inducing local bufferbloat)*
   - `max_splittable_remaining_bytes >= 2 * MIN_SPLIT_BYTES` (`2 MiB`)
   - *Saturation Stop:* If adding a worker yielded `< 10%` marginal throughput gain, **hold `N` steady** (stops wasting sockets on fast HTTP/2 CDNs where 2–4 streams already saturate 1 Gbps!).
3. **AIMD Multiplicative Backoff (Server Throttling / WAF Protection):**
   - On HTTP `429 Too Many Requests`, `503 Service Unavailable`, or sudden mid-download `403` rate-limit:
     - Immediately cut `N = max(1, N / 2)`.
     - Honor `Retry-After` header (clamped to `[1 s, 300 s]`), or apply jittered exponential backoff `min(60 s, 2^attempt + uniform(0..1 s))`.
     - Persist the learned safe ceiling `host_cap = N` in `host_policies` (SQLite) with a `1 hour` TTL so subsequent downloads from the same host don't re-trigger WAF bans!
4. **Regression Step-Down:**
   - If `S_ewma < 0.85 * S_peak_at_prev_N` for `2` consecutive epochs (self-congestion or server per-IP throttling penalty): step down `N = max(1, N - 1)` and set `cooldown = 4.0 s`.

### 2.3 Dynamic In-Half Splitting (Block-Aligned)
- Block alignment constant: `BLOCK_SIZE = 1 MiB` (`1_048_576` bytes).
- Whenever a worker completes its assigned segment `[start, end)` and `active_workers < N`:
  1. Select the active segment with the largest unconsumed remaining range `rem = seg.end - seg.cursor`.
  2. Require `rem >= 2 * BLOCK_SIZE` (`2 MiB`).
  3. Compute split midpoint aligned to `BLOCK_SIZE`:
     `mid = align_up(seg.cursor + rem / 2, BLOCK_SIZE)` (ensuring `seg.cursor < mid < seg.end`).
  4. Atomically shrink the active segment's upper bound to `seg.end = mid` (notifying its worker to stop reading at `mid` and drop any excess buffered bytes `>= mid`), and allocate a new segment `[mid, old_end)` to the idle worker.
  5. **Why `1 MiB` Alignment Matters:** Aligning splits to `BLOCK_SIZE` ensures almost every `1 MiB` block is owned cleanly by a single writer stream, simplifying rolling BLAKE3 block verification and crash checkpoints!

### 2.4 Tail-Chunk Hedging (Straggler Elimination)
When a download is near completion (no other splittable segments remain):
- **Trigger Condition:** Only 1 unfinished segment remains with `rem <= 4 MiB`, its worker's local EWMA speed has stayed `< 20%` of the download's recent aggregate EWMA for `>= 3.0 s` (or read idle `>= 3.0 s`), and `hedged_worker_active == false`.
- **Action:** Spawn at most **1** speculative hedged worker on a **fresh connection** requesting `Range: bytes=<cursor>-<end - 1>`.
- **Duplicate-Write Safety:** Both primary and hedged workers submit chunks through the segment lease coordinator. Any byte span with `offset < segment.committed_cursor` is discarded before entering the write buffer; whichever worker advances past the stall first cancels the lagging sibling's `CancellationToken`.

### 2.5 Range Priority Classes (Enabling Phase 4 Instant Media Preview)
The scheduler natively supports three priority modes selectable per download (no scheduler rewrite in Phase 4):
1. **`NormalSegmented` (Default):** Classic dynamic in-half splitting across `[0, total_len)` for maximum throughput.
2. **`Sequential`:** Assigns `1 MiB`-aligned ranges strictly in ascending byte order (`0..`, `1M..`, `2M..`) across `N` workers so the prefix grows contiguously for live playback.
3. **`HeadTailPreview` (Media Preview Mode):**
   - Reserves two **Priority-0** zones before filling the middle:
     - **Head Zone:** `[0, min(align_up(2% * total_len, 1 MiB), 16 MiB))`
     - **Tail Zone:** `[total_len - min(align_up(2% * total_len, 1 MiB), 16 MiB), total_len)` *(captures trailing MP4 `moov` atom / MKV Cues / ZIP Central Directory)*
   - Once both Priority-0 zones are flushed and verified, emits `MediaPreviewReady` event and continues downloading the middle zone in `Sequential` (for streaming) or `NormalSegmented` order.

---

## 3. File I/O, Bounded Coalescing Ring Buffer & Storage (`dm-storage`)

### 3.1 Filesystem Capability Probing & Pre-Allocation Strategy
Before creating `<filename>.ddpart`, `dm_platform::fs::probe_volume(dest_dir)` inspects the target filesystem and available space:

| Filesystem Type | Free Space Check | File Size Guard | Allocation Strategy |
| :--- | :--- | :--- | :--- |
| **NTFS / ReFS** (Windows) | Required (`size + 64 MiB` safety margin) | Up to FS max | Unprivileged `FSCTL_SET_SPARSE` (`SetSparse = TRUE`) + `SetEndOfFile` (`File::set_len`) during download *(never `SetFileValidData`, which requires admin privilege & leaks disk sectors)*; best-effort `FSCTL_SET_SPARSE` (`SetSparse = FALSE`) on finalization once 100% written. |
| **APFS** (macOS) | Required | Up to FS max | `fcntl(F_PREALLOCATE)` (`F_ALLOCATEALL`) + `ftruncate(size)`. |
| **ext4 / XFS / Btrfs** (Linux) | Required | Up to FS max | `fallocate(0, 0, size)` (instant extent reservation, zero fragmentation, zero zero-fill). |
| **exFAT** (External USB/SD) | Required | Up to FS max | **Lazy / chunked growth** (no upfront `set_len(size)`—avoids blocking multi-second zero-fill on USB drives). |
| **FAT32 / msdos** | Required | **Fail fast if `size > 4_294_967_295` bytes (4 GiB - 1)** | Lazy / chunked growth with clear actionable error if file exceeds FAT32 limit. |

### 3.2 Bounded Per-Download Coalescing Write-Back Buffer
To saturate `>= 1 Gbps` without exhausting RAM or thrashing HDD heads with tiny 4–16 KiB network reads:

```mermaid
flowchart LR
    W1["Worker 1 (bytes::Bytes)"] --> SEM["Byte-Budget Semaphore (16 MiB default / 64 KiB permits)"]
    W2["Worker 2 (bytes::Bytes)"] --> SEM
    WN["Worker N (bytes::Bytes)"] --> SEM
    SEM --> RB["Per-Segment Coalescing Buffer (flush >= 512 KiB–1 MiB aligned)"]
    RB --> Q["Bounded Channel -> Dedicated Download Disk Writer Thread"]
    Q --> IO["Positioned Write (write_all_at / seek_write) -> .ddpart"]
    IO --> B3["1 MiB Block BLAKE3 Hasher"]
    B3 --> SYNC["Periodic Barrier (every 8 MiB or 2 s): sync_data() -> SQLite WAL Commit"]
```

- **Reduced-Copy Memory Bound:** Each active download owns a `tokio::sync::Semaphore` initialized to `256` permits (`256 * 64 KiB = 16 MiB`; configurable up to `512` permits = `32 MiB`). Workers acquire permits *before* pushing `Bytes` chunks into the coalescer and release them *only after* the OS disk writer finishes `write_all_at`/`seek_write`. If disk I/O stalls, workers naturally pause reading sockets, propagating TCP/QUIC flow-control backpressure directly to the server!
- **Strict Block-Aligned Checkpoint Boundary Invariant:** `verified_cursor` advances **ONLY at completed `1 MiB` (`2^10` BLAKE3 chunks) block boundaries (plus the final EOF partial block)**. Sub-block tail bytes still accumulating in RAM or flushed mid-block do not advance `verified_cursor` in SQLite until their full `1 MiB` block completes and its `blake3::hazmat` subtree chaining value is stored in `download_block_hashes`—closing any partial-block unhashed checkpoint gap!
- **Aligned Write Coalescing:** The coalescer batches adjacent `Bytes` slices per segment and dispatches a single contiguous write to the OS writer thread once a span reaches `512 KiB`–`1 MiB` (preferring `1 MiB` block-aligned flushes), or when a segment finishes or a checkpoint timer (`2.0 s`) fires.
- **Single-Owner File Handle per Download:** Each active download's `.ddpart` file handle is exclusively owned by **one** serialized writer task on a dedicated I/O thread pool. This completely eliminates Windows `FileExt::seek_write` concurrent file-pointer race conditions while leaving a clean `StorageBackend` trait slot for optional Linux `io_uring` (gated behind runtime kernel/seccomp capability detection in future optimization).

### 3.3 Finalization (`O(1)` Atomic Same-Volume Completion & Zero Re-Read BLAKE3)
When all byte ranges `[0, total_len)` are written and verified:
1. Flush remaining coalesced spans and call `file.sync_data()`.
2. **Instant `< 1 ms` Standard BLAKE3 Finalization (Zero Full-File Disk Re-Read):**
   - Multi-segment downloads arrive out of order, so linearly re-reading a 10–50 GB file at 100% would break our `< 50 ms` completion SLO.
   - Because `1 MiB` = `1024` (`2^10`) BLAKE3 `1024`-byte chunks (an exact power-of-two BLAKE3 subtree!), each completed `1 MiB` block's `ChainingValue` computed via **`blake3 1.8.9` `blake3::hazmat::HasherExt`** (`set_input_offset(block_index * 1_048_576)` + `finalize_non_root()`) and stored in `download_block_hashes` is folded in RAM via `merge_subtrees_non_root` and `merge_subtrees_root` to produce the **exact standard `blake3::hash()`** in `< 1 ms` with **zero disk I/O**! *(Single-block files `<= 1 MiB` finalize directly via standard `Hasher::finalize()`. Verified by `proptest` equivalence across edge sizes `0`, `1`, `1024`, `1 MiB - 1`, `1 MiB`, `1 MiB + 1`, multi-MiB + tail.)*
   - A linear disk read pass runs **ONLY** when the user explicitly requests `SHA-256`, `SHA-512`, or `MD5` verification.
3. On Windows NTFS, issue best-effort `FSCTL_SET_SPARSE` (`SetSparse = FALSE`) now that 100% of bytes are populated.
4. Apply **OS Mark-of-the-Web (MOTW)** to `<name>.ddpart` *before* final rename (so the file is never exposed to OS shells/Explorer without MOTW even for 1 millisecond!):
   - Windows: write `<name>.ddpart:Zone.Identifier` (`[ZoneTransfer]\r\nZoneId=3\r\nReferrerUrl=...\r\nHostUrl=...`, stripping query secrets/tokens and userinfo).
   - macOS: `setxattr("com.apple.quarantine", ...)`.
   - Linux: `setxattr("user.xdg.origin.url", ...)` (best-effort if FS supports xattrs).
5. **TOCTOU-Safe Non-Clobbering Atomic Same-Volume Rename + Windows Defender Lock Retry:**
   - When `Overwrite = false` (default), use OS non-clobbering rename primitives inside the `name (1).ext` collision loop so existing files and symlinks can **never** be clobbered via TOCTOU races:
     - **Linux:** `renameat2(..., RENAME_NOREPLACE)`
     - **macOS:** `renamex_np(..., RENAME_EXCL)`
     - **Windows:** `MoveFileExW(..., 0)` (explicitly omitting `MOVEFILE_REPLACE_EXISTING`)
   - **Windows Defender Sharing-Violation Retry:** Immediately after writing `:Zone.Identifier`, Windows Defender real-time scanning can transiently lock `.ddpart` with `ERROR_SHARING_VIOLATION` (`32`) or `ERROR_ACCESS_DENIED` (`5`). Retry the rename with bounded exponential backoff (`25 ms -> 50 ms -> 100 ms -> 250 ms -> 500 ms`, max total `5 s`) before surfacing a disk error.
6. On Unix, call `fsync()` on the parent directory fd to persist the directory entry.
7. Commit `status = Completed` in SQLite WAL (`dm-db`).

---

## 4. Download State Machine, Resume & 1-Click Smart Refresh

### 4.1 Formal State Machine

```mermaid
stateDiagram-v2
    [*] --> Queued
    Queued --> Probing: scheduler_admit
    Probing --> Running: probe_ok
    Probing --> AwaitingRefresh: auth_or_token_expired(401/403/410)
    Probing --> Failed: fatal_error

    Running --> Paused: user_pause / schedule_pause
    Running --> AwaitingRefresh: mid_download_expired(401/403/410)
    Running --> Verifying: all_bytes_flushed
    Running --> Failed: unrecoverable_error / remote_changed
    Running --> Cancelled: user_cancel

    Paused --> Probing: user_resume
    Paused --> Cancelled: user_cancel

    AwaitingRefresh --> Probing: refresh_url_submitted
    AwaitingRefresh --> Paused: user_pause
    AwaitingRefresh --> Cancelled: user_cancel

    Verifying --> Finalizing: integrity_ok
    Verifying --> Failed: checksum_mismatch
    Finalizing --> Completed: rename_and_db_commit_ok
    Finalizing --> Failed: disk_error

    Failed --> Probing: user_retry
    Failed --> Cancelled: user_cancel
    Completed --> [*]
    Cancelled --> [*]
```

### 4.2 Resume Identity Validation & Corruption Defense
When resuming a `Paused` or crash-recovered download:
1. Send `If-Range: <saved_etag_or_last_modified>` (or verify `ETag` + `Last-Modified` + `Content-Length` during `Probing`).
2. **Identity Mismatch Rule:** If the remote server indicates the file changed (different strong `ETag` or `Content-Length` mismatch, or `200 OK` returned instead of `206 Partial Content` on a ranged resume):
   - **NEVER** blindly overwrite offsets in `.ddpart`.
   - Transition to `Failed(RemoteFileChanged)` and notify client so user can choose *Restart from 0* or *Save as New File*.
3. **Rolling Block Integrity Verification:** During crash recovery (unclean shutdown detected via `dirty = 1` flag in DB), re-hash the last uncheckpointed boundary block(s) against stored `1 MiB` BLAKE3 hashes; any block missing a durable hash or failing verification is rolled back to the last verified `1 MiB` boundary and re-downloaded cleanly.

### 4.3 1-Click Expired Signed-URL Smart Refresh Protocol
Modern cloud hosts (S3 presigned URLs, Google Drive, CDN tokenized links) expire URLs mid-download, returning `401`, `403`, or `410`.

1. **Detection:** When a resumable download with `bytes_downloaded > 0` hits `401`/`403`/`410` (and is not a temporary `429` rate limit), `dm-daemon` flushes & syncs completed blocks, pauses all workers cleanly, transitions to **`AwaitingRefresh`**, and broadcasts `SmartRefreshRequired { download_id, original_url, referrer_url, filename }`.
2. **Capture (CLI / Desktop UI / Phase 3 Extension):** User clicks **Refresh Link** -> browser opens `referrer_url` (or user supplies the fresh URL via CLI `downdeck refresh <id> <new_url>`), extension intercepts the fresh signed download URL + consented cookies/headers, and calls `POST /v1/downloads/{id}/refresh`.
3. **Cryptographic Pre-Resume Verification (Prevents Swapping Wrong File!):**
   - If `< 64 KiB` of Block 0 was ever durably written before expiration, restart cleanly from byte `0` using `new_url` without requiring a verification sample.
   - Otherwise, `dm-daemon` probes `new_url` and checks:
     1. `new_content_length == saved_content_length` (mandatory).
     2. If both strong `ETag`s exist and match -> **verified**.
     3. If `ETag` is absent or differs across CDN edge mirrors -> daemon fetches a **verification sample** (`Range: bytes=0-1048575`, i.e., Block 0, or `0-65535` if Block 0 isn't complete yet) from `new_url` and compares its **BLAKE3 digest** against the locally verified Block 0 chaining value/sample on disk!
   - **Only if identity matches** does `dm-daemon` atomically update `url` + ephemeral auth headers in memory/DB and resume seamlessly from the exact remaining byte offsets. If identity fails, reject with `409 Conflict (RefreshIdentityMismatch)` without touching `.ddpart`.

---

## 5. Native Stream Jobs *(Phase 7, `M7.1`)*

An HLS or DASH stream is saved as one `.mp4` with no other program. The code is in `dm-protocols` (`stream/`) and `dm-daemon` (`orchestrator/streams.rs`). A job has the scheme `stream` and the state path `Queued → Running → Finalizing → Completed`, with `Paused`, `Failed` and `Cancelled` as for any download. It has no `Probing` or `Verifying` step.

1. **Plan.** The playlist or manifest becomes a finite list of segments per track before any media is requested. Limits: playlist `2 MiB`, `128` variants, `20,000` segments per track, init section `1 MiB`, `1,024` keys. Live streams, multi-period manifests and anything but clear or `identity` `AES-128` are refused. A second DRM check runs on every playlist text and on every init section.
2. **Fetch.** Every request goes through `dm-net`. Parallel segments are limited by the per-download connection setting and by what the host has been seen to accept. Each segment is written to the staging folder `.downdeck-<id>.stream` beside the target, synced, and only then recorded in the `stream_segments` table. The connection is free for the next segment as soon as the response has arrived; at most as many finished segments as connections wait to be synced and recorded.
3. **Resume.** A new run plans again. If the plan's fingerprint is unchanged, only segments without a record are fetched; otherwise the job starts over. Keys are fetched again and are never stored.
4. **Assemble (`Finalizing`).** The first pass reads only metadata and fixes the exact size of the `moov` box. The second pass writes the file with `moov` in front and hashes the bytes with `BLAKE3` as they are written. Progress is reported as media bytes written. The hash is stored in one transaction before the rename.
5. **Finalize.** The OS download mark is applied, the file is renamed without replacing another one, and the staging folder is removed before the row says `Completed`. A daemon that stops during assembly leaves no file under the target name; the job is `Paused` after restart and assembles again from the staged segments.

Cancel and delete remove the staging folder. The daemon removes left-over folders of finished jobs when it starts.
