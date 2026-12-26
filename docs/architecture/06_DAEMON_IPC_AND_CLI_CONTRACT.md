# 06 — Daemon IPC, Lifecycle & CLI Contract

**Status:** Stage 0B Approved (Patched & Locked for Stage 0C)  
**Crates Covered:** `dm-protocol`, `dm-ipc` (`server` / `client` features), `dm-daemon`, `dm-cli`, `dm-platform`  
**Transport Stack:** `axum 0.8.9` + `hyper 1.13.1` + `hyper-util 0.1.21+` + `tokio-tungstenite 0.29.0` + `windows-sys 0.101.0` (Zero `reqwest`, zero `protoc`)

---

## 1. Local IPC Transport Architecture

`dm-daemon` **never** binds an unauthenticated localhost TCP port (`127.0.0.1:PORT`) in default local mode, eliminating browser CSRF, localhost DNS-rebinding, and multi-user local snooping.

### 1.1 Unix Transport (Linux & macOS — Unix Domain Sockets)
- **Socket Path:**
  - Standard Linux: `$XDG_RUNTIME_DIR/downdeck/daemon.sock` (without `XDG_RUNTIME_DIR`: `<data folder>/run/daemon.sock`).
  - Standard macOS: `~/Library/Application Support/downdeck/run/daemon.sock`.
  - Portable Mode: `<portable_root>/data/run/daemon.sock` — **Path-Length Guard:** Unix `sockaddr_un.sun_path` is limited to `104` bytes on macOS (`108` on Linux). If the portable path exceeds `96` bytes, deterministically hash the canonical portable root into `/tmp/dd-<uid>-<sha256_12>/daemon.sock` (`0700` dir).
- **OS Permissions:** Parent directory created with `0700`; socket file set to `0600` immediately upon bind.
- **Listener Integration:** `tokio::net::UnixListener` natively implements `axum::serve::Listener`.

### 1.2 Windows Transport (Custom `NamedPipeListener` Implementing `axum::serve::Listener`)
- **Pipe Name:** `\\.\pipe\downdeck-<user_sid_hash>-<mode_id>` where `<mode_id>` is `std` in standard OS mode or `port-<sha256_12(canonical_portable_root)>` in portable mode—ensuring multiple portable instances for the same Windows user never collide on pipe names.
- **Mandatory OS ACL Hardening & RAII Memory Safety (`windows-sys 0.101.0`):**
  - Query current process user SID via `OpenProcessToken` + `GetTokenInformation(TokenUser)` + `ConvertSidToStringSidW`.
  - Build a `SECURITY_DESCRIPTOR` via `ConvertStringSecurityDescriptorToSecurityDescriptorW` using SDDL **`D:(A;;GA;;;<USER_SID>)`** (grants Generic All *solely* to the current OS user; denies all other local accounts and guests).
  - **RAII `LocalFree` Guards:** Both `ConvertSidToStringSidW` (`PWSTR`) and `ConvertStringSecurityDescriptorToSecurityDescriptorW` (`PSECURITY_DESCRIPTOR`) allocate via Win32 `LocalAlloc`; wrap both pointers in small `Drop`-implementing RAII guards (`LocalAllocGuard`) calling `LocalFree` so neither error paths nor panics ever leak Win32 heap allocations.
  - Configure `tokio::net::windows::named_pipe::ServerOptions`:
    - `reject_remote_clients(true)` (blocks SMB remote-pipe access)
    - `access_inbound(true)` + `access_outbound(true)`
    - Create pipe via `unsafe { opts.create_with_security_attributes_raw(pipe_name, &mut sa as *mut _ as *mut _) }` (isolated cleanly inside `dm-platform::windows::ipc`).
- **Concurrent Pipe-Instance Rotation Loop & Transient Backoff (Prevents `ERROR_PIPE_BUSY` & CPU Spin):**
  Windows Named Pipes handle **one** client per server instance; if a server waits until after handling a request to create the next instance, concurrent clients (CLI + Desktop UI + Extension) hit `ERROR_PIPE_BUSY`. Our custom `NamedPipeListener` implementing `axum::serve::Listener` solves this deterministically:
  1. Constructor creates the initial listening instance with `first_pipe_instance(true)` and stores it in `self.next_pipe`.
  2. Inside `async fn accept(&mut self) -> (NamedPipeServer, NamedPipeAddr)` *(note: `axum::serve::Listener::accept` returns `(Io, Addr)` directly, not `Result`, so internal error handling must never busy-spin)*:
     - Loop awaiting `self.next_pipe.connect().await`. On transient Win32 errors (e.g., client disconnected before accept, `ERROR_NO_DATA`, transient handle exhaustion), log at `debug`/`warn`, sleep with bounded exponential backoff (`10 ms -> 50 ms -> 200 ms`, capped at `500 ms`), recreate `self.next_pipe`, and retry.
     - **Immediately** allocate the replacement listening instance with `first_pipe_instance(false)` and the identical `SECURITY_ATTRIBUTES` DACL, swapping it into `self.next_pipe` **before** returning the connected pipe!
     - Return `(connected_pipe, NamedPipeAddr)` so `axum::serve` spawns the HTTP/1.1 + WebSocket handler concurrently while the replacement pipe is already listening for the next client.

### 1.3 Client-Side Local HTTP & WebSocket Transport (`dm-ipc` `client` Feature)
Both `dm-cli` and the Phase 2 Tauri Rust backend share `dm-ipc` (compiled with `default-features = false, features = ["client"]`, pulling zero `axum` server or `reqwest` code):
- **HTTP Requests:** `hyper 1.13.1` (`hyper::client::conn::http1::handshake`) + `hyper_util::rt::TokioIo` directly over `UnixStream` (Unix) or `ClientOptions::new().open(pipe_name)` (Windows, with jittered retry `5 ms..50 ms` up to `500 ms` on transient `ERROR_PIPE_BUSY`).
- **WebSocket Event Stream:** `tokio-tungstenite 0.29.0` (`client_async`) upgrading over the exact same `UnixStream` or `NamedPipeClient` with `Authorization: Bearer <token>`.

---

## 2. Authentication & Session Bearer Token Lifecycle

Even with strict OS same-user ACLs, `dm-daemon` enforces **defense-in-depth bearer authentication**:
1. On daemon startup, generate a fresh 256-bit cryptographically random hex token (`32` bytes via OS CSPRNG).
2. Write the token atomically (`temp -> chmod 0600 / current-user DACL -> rename`) to `<run_dir>/daemon.token`.
3. Every HTTP request and WebSocket upgrade to `/v1/*` MUST send `Authorization: Bearer <token>`, verified via constant-time byte comparison (`subtle::ConstantTimeEq` or fixed-time XOR accumulator).
4. Missing/invalid token returns `401 Unauthorized` without leaking internal state.
5. On graceful shutdown, remove `daemon.token` and unlink the Unix socket.

---

## 3. Versioned API Contract (`/v1/...`)

All payloads are UTF-8 JSON (`Content-Type: application/json`), typed in `dm-protocol::v1`. Unknown fields in responses are ignored by clients for forward compatibility.

### 3.1 HTTP Endpoints

| Method & Path | Purpose | Key Request / Query Fields | Key Response Fields |
| :--- | :--- | :--- | :--- |
| `GET /v1/health` | Liveness & capability check | *(none)* | `{ "api_version": 1, "daemon_version", "pid", "portable": bool, "uptime_ms", "active_downloads" }` |
| `GET /v1/stats` | Aggregate queue/history counts & live rate (G1) | *(none)* | `{ "counts_by_state": {...}, "counts_by_category": {...}, "global_bps", "active", "queued" }` |
| `POST /v1/daemon/shutdown` | Graceful daemon stop | `{ "timeout_ms"?: 5000 }` | `202 Accepted` |
| `POST /v1/downloads` | Enqueue 1+ downloads | `{ "url", "referrer_url"?, "headers"?: {..}, "dest_dir"?, "filename"?, "priority_mode"?, "expected_checksum"?: { "algo", "hex" }, "proxy"?, "allow_private_network"?: false, "start_paused"?: false, "tags"?: [] }` | `201 Created` `{ "id", "state", "dedup_warning"?: { "existing_id", "final_path" } }` |
| `GET /v1/downloads` | List queue / history. All filters are optional and apply before the pages are made; an unknown state is a `400` | `?state=Running,Queued&category=&min_bytes=&created_after_ms=&limit=100&cursor=` | `{ "items": [DownloadSummary], "next_cursor"?: string }` |
| `GET /v1/downloads/{id}` | Full download + segment map | *(none)* | `{ DownloadDetail, "segments": [SegmentView] }` |
| `GET /v1/downloads/{id}/peers` | *(Phase 6, M6.3)* Live swarm view of a torrent | — | `200 OK` `{ id, is_torrent, peer_count, peers[{addr, bytes_downloaded, evicted}], peers_redacted, bytes_from_peers, bytes_from_webseeds, webseeds[{host, bytes_downloaded, evicted}] }`. **Local IPC** callers receive `peers`; **remote** callers receive `peers: []`, `peers_redacted: true` and only the counts, byte totals and per-webseed `host` (peer IPs never cross the network). A non-torrent download answers `200` with `is_torrent: false`, zero counts; an unknown id `404`. Class `read`. |
| `POST /v1/downloads/{id}/pause` | Pause cleanly | *(none)* | `200 OK` `{ "id", "state": "Paused" }` |
| `POST /v1/downloads/{id}/resume` | Resume paused/failed (or restart cleanly) | `{ "restart_from_zero"?: false }` *(set `true` to recover from `RemoteFileChanged` or `LocalFileCorrupted`; from a local caller also for a complete or cancelled download, which then starts again as a new one)* | `200 OK` `{ "id", "state": "Probing" }` |
| `POST /v1/downloads/pause-all` | Pause every queued **and** running download (durable; emits `StateChanged` per item) | *(none)* | `200 OK` `{ "affected": N }` *(Phase 2 M2.3 corrects Phase 1 behavior so queued items persist `Paused`)* |
| `POST /v1/downloads/resume-all` | Re-admit paused downloads in original queue order | `{ "restart_from_zero"?: false }` | `200 OK` `{ "affected": N }` |
| `POST /v1/downloads/{id}/cancel` | Cancel & delete `.ddpart` | `{ "delete_partial"?: true }` | `200 OK` `{ "id", "state": "Cancelled" }` |
| `DELETE /v1/downloads/{id}` | Remove history entry | `?delete_file=false` or `?trash=true` *(complete files go to the recycle bin; `422` when none can take them, and then nothing has changed)* | `204 No Content` |
| `POST /v1/downloads/{id}/refresh` | **1-Click Smart Refresh** | `{ "new_url", "referrer_url"?, "headers"?: {..} }` | `200 OK` `{ "id", "verified_by": "etag" \| "block0_blake3", "state": "Probing" }` or `409 Conflict` |
| `POST /v1/downloads/{id}/relink` | Re-link moved file | `{ "new_path", "verify_blake3"?: true, "move_file"?: false }` | `200 OK` `{ "id", "file_presence": "Relocated", "final_path" }`. With `move_file` (local callers only) the daemon itself moves the file: a complete one at once, an unfinished one at its end, without interrupting the transfer. A name that is taken gets a number |
| `POST /v1/downloads/{id}/verify` | Trigger integrity check | `{ "algo"?: "sha256", "expected_hex"? }` | `200 OK` `{ "matched": bool, "computed_hex", "blake3_hex" }` |
| `GET /v1/history/search` | FTS5 full-text search (sanitized tokens) | `?q=<query>&category=&presence=&limit=50&offset=0` | `{ "items": [DownloadSummary], "total_estimate", "elapsed_ms" }` |
| `GET/PUT /v1/settings` | Read / update config | Partial JSON patch (speed caps, H3 mode, max conns, buffer MB, default dir) | Updated `SettingsView` |
| `GET/POST/DELETE /v1/rules` | Smart routing rules CRUD | `RoutingRuleSpec` | Rule list / created rule |
| `GET /v1/events` *(WS)* | Live event subscription | `?interval_ms=100&detail_id=<optional>` | WebSocket JSON frames (see §3.3) |

### 3.2 Standard Error Envelope
Every non-2xx response returns a uniform, machine-actionable error body:
```json
{
  "error": {
    "code": "REFRESH_IDENTITY_MISMATCH",
    "message": "The refreshed URL serves a different file (Block 0 BLAKE3 mismatch).",
    "retryable": false,
    "details": { "expected_size": 1073741824, "actual_size": 1073741824 }
  }
}
```
Representative error codes: `UNAUTHORIZED`, `INVALID_URL`, `SSRF_BLOCKED`, `FAT32_SIZE_LIMIT`, `INSUFFICIENT_DISK_SPACE`, `REMOTE_FILE_CHANGED`, `REFRESH_IDENTITY_MISMATCH`, `NOT_FOUND`, `CONFLICT`, `INTERNAL_ERROR`.

### 3.3 Throttled WebSocket Event Stream (`/v1/events`)
To support `60 fps` UI rendering without flooding clients with thousands of events/second:
- **Coalesced Progress Batch (`ProgressBatch`):** Emitted on a bounded timer (default `100 ms` / 10 Hz; client may request `33–1000 ms`) containing only downloads whose metrics changed since the last tick:
  ```json
  {
    "type": "ProgressBatch",
    "seq": 4821,
    "ts_ms": 1797619200100,
    "global_bps": 128450560,
    "items": [
      {
        "id": "01J...",
        "downloaded_bytes": 536870912,
        "total_bytes": 1073741824,
        "speed_bps": 128450560,
        "eta_secs": 4,
        "active_workers": 6,
        "protocol": "h2",
        "segments": [
          { "id": 0, "start": 0, "end": 178257920, "cursor": 140509184, "bps": 21400000 }
        ]
      }
    ]
  }
  ```
- **Immediate Discrete Events (Unthrottled):** `StateChanged`, `SmartRefreshRequired`, `MediaPreviewReady`, `Completed`, `DownloadFailed`, `RuleApplied`.
- **Backpressure & Lag Recovery:** Each WS client owns a bounded broadcast subscription (`capacity = 256`). If a slow client falls behind, the server sends `{ "type": "Lagged", "missed": N }` and the client performs a single `GET /v1/downloads` resync—preventing unbounded server memory growth.

---

## 4. Daemon Lifecycle, Single-Instance Locking & Graceful Shutdown

```mermaid
sequenceDiagram
    participant CLI as dm-cli / Desktop App
    participant LOCK as daemon.lock + IPC
    participant D as dm-daemon
    participant DB as SQLite WAL + .ddpart

    CLI->>LOCK: Connect UDS / Named Pipe + Bearer Token
    alt Daemon Not Running
        CLI->>D: Spawn detached dm-daemon (matching --portable)
        D->>LOCK: Acquire exclusive daemon.lock (flock / LockFileEx)
        D->>DB: Open SQLite WAL, quick_check, reconcile dirty=1 / Finalizing
        D->>LOCK: Generate 256-bit token (0600/SID DACL) & bind IPC listener
        CLI->>LOCK: Retry connect (backoff up to 3 s) -> GET /v1/health
    end
    Note over D,DB: Active downloads run with 8 MiB / 2 s checkpoint barriers
    CLI->>D: POST /v1/daemon/shutdown (or SIGINT / SIGTERM)
    D->>D: Cancel root CancellationToken
    D->>DB: Flush write buffers -> sync_data(.ddpart) -> commit Paused (dirty=0)
    D->>DB: PRAGMA wal_checkpoint(TRUNCATE)
    D->>LOCK: Unlink token & socket -> release daemon.lock -> exit(0)
```

- **Crash Stale-Socket Recovery (Unix):** If `daemon.lock` is acquired cleanly by a newly starting daemon while an old `daemon.sock` file still exists on disk (left over after `SIGKILL`), `dm-daemon` safely unlinks the stale socket file before binding the new `UnixListener`.
- **Bounded Shutdown Timeout:** Graceful drain has a hard `5 s` ceiling before forcing exit (safe because crash-recovery invariants in `05_DATA_PERSISTENCE_AND_HISTORY.md` protect any in-flight bytes).

---

## 5. Forward-Compatibility Mapping (Phases 3 & 6)

### 5.1 Phase 3 — Browser Extension Native Messaging Host (`downdeck-native-host`) — Contract v1
**Status:** implemented v1 (Phase 3 Milestones 3.1–3.2; extension UI/interception & registration CLI follow in M3.3–M3.5). Normative detail lives in `openspec/changes/phase-3-browser-integration/{design.md,specs/}`; this section is the contract summary every client must honour.

**Process & boundaries.** `downdeck-native-host` (crate `dm-native-host`, 10th workspace crate) is launched **by the browser**; the manifest `path` carries no arguments. It depends only on `dm-protocol`, `dm-ipc` (`client`), `dm-platform`, `serde`, `serde_json`, `tokio`, `url`, `thiserror` and contains none of `ring`, `reqwest`, `openssl`, `native-tls`, SQLite, GUI, `clap`, `dm-core/db/net/storage`. It resolves Standard vs Portable from **its own executable directory** (`.portable`) via `dm_platform::resolve_app_dirs`, adopts a running daemon through `GET /v1/health`, and **never starts the daemon** except on an explicit user-gesture `start_daemon` request (path from a validated side-config `downdeck-native-host.json`). The extension never receives `daemon.token`, pipe/socket names, or arbitrary filesystem paths.

**Caller verification (before reading stdin).** Chromium: exactly one non-flag argument equal to `chrome-extension://<id>/` with `<id>` in the compiled-in allowlist; `--parent-window=<digits>` tolerated in any position; anything else ⇒ exit `3`. Firefox: `argv[1]` an existing `.json` path and `argv[2]` the compiled-in gecko ID. Dev extension IDs exist only in builds with `debug_assertions` or feature `dev-extension-ids` and are absent from release binaries.

**Framing.** 4-byte **little-endian `u32`** length + UTF-8 JSON. Inbound max `2 MiB` (checked before allocation); outbound max `512 KiB` (Chrome caps host→browser at 1 MB); zero-length frame, invalid UTF-8, and a stalled partial frame (`10 s`) terminate the session. **Duplicate object keys at any depth are rejected before typed decoding** (`frame.rs::reject_duplicate_keys`); requests decode only into `deny_unknown_fields` structs/tagged enums.

**Messages.** Every message has `"v": 1`. Requests `{v, rid:u32, op, …}`; success `{v, rid, ok:true, …}`; failure `{v, rid, ok:false, error:{code, message}}`; events `{v, event, …}`.

| `op` | Request | Result (summary) |
| :-- | :-- | :-- |
| `hello` | `client{kind, ext_version}` | `host_version`, `native_protocol_version`, `api_version`, `daemon{state, version?, portable?}` |
| `status` | — | `active_downloads`, `queued`, `global_bps`, `awaiting_refresh`, `max_concurrent?` |
| `enqueue` | `source` (`intercept`\|`context_menu`\|`linkgrabber`), `start_paused?` (never with `intercept`), `items[1..500]` (`url`, `referrer?`, `title?`, `filename_hint?`, `size_hint?`, `mime_hint?`, `headers?`, `consent{cookies,authorization}`) | `accepted[{index,id,state,committable,dedup?}]`, `rejected[{index,code}]`, `dropped_headers` |
| `confirm` | `id`, `commit?` | `state`, `downloaded_bytes`, `committable`, `committed` (**`commit:true` is the single commit point**), `matches` (`yes`\|`no`\|`unknown`: the daemon's size and type against `size_hint` and `mime_hint`; `no` is never committed) |
| `abort_handoff` | `id` | `aborted:true` — only for ids created by a still-unconfirmed **`source:"intercept"`** enqueue of this session (`context_menu`/`linkgrabber` jobs are committed on creation; `refresh` never registers a job; all other ids ⇒ `not_abortable`); cancels with `delete_partial` and removes the history row |
| `list_attention` | `cursor?` | `items[{id, filename, host, referrer?, age_secs}]`, `next_cursor?` (`state=AwaitingRefresh`) |
| `refresh` | `id`, `new_url`, `referrer?`, `headers?`, `consent` | `verified_by`, `state` (identity check stays in `dm-core`; `409 RefreshIdentityMismatch` surfaces as `daemon_error`) |
| `pause_all` / `resume_all` | — | `affected` |
| `subscribe` / `unsubscribe` | — | host opens one `/v1/events?interval_ms=1000` socket; events `daemon_state`, `attention`, `summary` |
| `start_daemon` | — | `state` |

Closed error codes: `invalid_request`, `invalid_url`, `unsupported_scheme`, `too_many_items`, `header_rejected`, `queue_full`, `not_abortable`, `daemon_offline`, `daemon_error{http,daemon_code}`, `frame_too_large`, `empty_frame`, `unsupported_version{supported:[1]}`, `rate_limited`, `internal`. Messages are fixed strings (no echoed input, paths, pipe names, or tokens).

**Forwarding rules.** The host builds `EnqueueRequest` itself and may set only `url`, `referrer_url`, `source_title`, sanitized `headers`, a sanitized `filename` hint, `tags:["browser:<kind>"]`, and `start_paused`. It **never** forwards `dest_dir`, `proxy`, `allow_private_network`, `max_bps`, `max_conns`, `priority_mode`, `expected_checksum`. Header allowlist: `Cookie` (consent), `Authorization` (consent), `User-Agent`, `Accept`, `Accept-Language`; all else dropped; CR/LF/NUL/non-ASCII/duplicate (case-insensitive) names reject the item; `<= 5` headers, `Cookie <= 8 KiB`, `<= 16 KiB` total. Limits: `500` items/frame, `20` `enqueue`/s, `8` in flight.

**Hand-off semantics (client side contract).** Browser downloads are cancelled only after `confirm{commit:true}`; every failure after `enqueue` calls `abort_handoff` first; `queue_full` or a `Queued` result fails open immediately; every other error leaves the browser download untouched.

**Daemon backstop (Phase 3 M3.2, additive, approved).** `POST /v1/downloads` and `POST /v1/downloads/{id}/refresh` additionally reject request `headers` that contain CR/LF/NUL, name `Host`, `Range`, `If-Range`, `Content-Length`, `Transfer-Encoding`, `Accept-Encoding`, `Connection`, `Upgrade`, `TE`, `Expect`, or `Proxy-*`, exceed `32` entries, or exceed `16 KiB` total (`400` + standard error envelope; existing valid clients unaffected). On cross-origin redirect hops `dm-net` sends only an **origin-trimmed `Referer`** (in addition to the existing `CVE-2026-64684` credential stripping).

### 5.1.1 `downdeck native-host` — registration CLI contract (Phase 3, M3.4)
Registration is **explicit and opt-in**: nothing is written at install time, first run, or by the extension.

| Command | Behaviour |
| :--- | :--- |
| `downdeck native-host status [--json]` | Per browser × OS target: `absent` / `installed` / `stale` / `foreign` / `unsupported-sandbox`; shows the active registration (Standard or Portable root). Read-only. |
| `downdeck native-host install [--browser chrome,edge,firefox,brave,chromium\|all] [--portable <DIR>] [--manifest-dir <DIR>] [--extension-id <ID>…] [--yes\|--dry-run] [--json]` | Prints the **exact plan** (files + registry values), requires `--yes`; copies the host to a stable per-user dir (Standard) or registers `<root>/downdeck-native-host` (Portable); writes per-user manifests/registry values only; writes `downdeck-native-host.json`. `--extension-id` is honoured only in builds with `dev-extension-ids`. |
| `downdeck native-host uninstall [--browser …] [--yes]` | Removes only entries bearing the marker description; leaves `foreign` entries; deletes the host copy only if unreferenced. |

Per-user targets: Windows `HKCU\Software\Google\Chrome\NativeMessagingHosts\io.github.mfayize.downdeck.native_host` (Chrome and Brave), `…\Microsoft\Edge\…`, `…\Mozilla\…`, `…\Chromium\…`; macOS `~/Library/Application Support/{Google/Chrome,Microsoft Edge,Mozilla,Chromium}/NativeMessagingHosts/`; Linux `~/.config/{google-chrome,microsoft-edge,chromium}/NativeMessagingHosts/` and `~/.mozilla/native-messaging-hosts/`; Brave on macOS/Linux per the M3.4 empirical result. Chromium manifests carry `allowed_origins`, Firefox manifests `allowed_extensions` (separate documents). Desktop exposes the same operations through four ACL'd commands `native_host_status`, `native_host_install_plan`, `native_host_install`, `native_host_uninstall`.

### 5.2 Phase 6 — Authenticated Remote Daemon Mode (Docker / NAS / Headless)
- The **same handlers** (`build_router`) are served by an opt-in TLS TCP listener behind a **separate** auth/scope middleware stack: `--listen-remote <ADDR> --tls-cert <PEM> --tls-key <PEM> [--public-origin <URL>] [--trust-proxy] [--trusted-proxy-cidrs <CIDR,…>] [--insecure-allow-plaintext-remote] [--remote-admin] [--remote-dest-root <DIR>]`. A default daemon opens **no** TCP socket; the local IPC stack (file token, any `Origin` rejected) is unchanged. Startup is fail-closed: plaintext non-loopback, group/world-readable key, invalid PEM or **zero API keys** abort.
- **Credentials:** long-lived `ddk_<id8>_<secret43>` API keys (Argon2id PHC verifier in SQLite, shown once, scoped `read`/`control`/`admin`, revocable; never the local file token). `Authorization: Bearer` for CLI/TUI/API; cookie session for the Web UI: `POST /v1/auth/session` (exact `Origin` == `--public-origin`, JSON body) sets `__Host-downdeck_session` (`HttpOnly; Secure; SameSite=Strict; Path=/`), state-changing cookie requests need `X-Downdeck-CSRF` + exact `Origin`; cookie login is disabled on plaintext listeners. Tokens in URLs are rejected (`400`).
- **Cost control (P1):** `Authorization`/login input `> 256` bytes rejected before Argon2; per-IP failure bucket (`10/min` burst → lockout `1`–`15 min`, `429`); Argon2 in `spawn_blocking` behind `Semaphore(4)` (`503` on acquire timeout); verified-key cache (`<=64`, `60 s`, SHA-256-keyed, constant-time scan, evicted on revoke); uniform `401`.
- **Trusted proxy (P4):** `X-Forwarded-*` honoured only from `--trusted-proxy-cidrs` (default `127.0.0.1/32, ::1/128`), client IP = right-to-left walk past trusted entries; `--trust-proxy` on a non-loopback bind requires explicit CIDRs.
- **Destination jail (P6):** `--remote-dest-root` confines `dest_dir`/`default_dest_dir`/rule paths on `POST /v1/downloads`, `/v1/protocols/metalink`, `/v1/protocols/torrent`, `/v1/media/enqueue`, `PUT /v1/settings`, `POST|PUT /v1/rules` for every remote caller; `allow_private_network` forced `false`.
- **WebSocket:** `/v1/events` re-checks `Origin` + credentials; remote subscribers `<= 8` total / `<= 4` per client inside `MAX_WS_SUBSCRIBERS = 32`.

**Per-route scope table (deny-by-default; every router route must have a row — CI-enumerated).** Classes: `public` · `read` · `control` · `admin` (served only with `--remote-admin`) · `local-only` (never served remotely). `J` = destination jail.

| Class | Routes |
| :-- | :-- |
| `public` | `POST /v1/auth/session` |
| `read` | `GET|DELETE /v1/auth/session`, `GET /v1/health`, `/v1/stats`, `/v1/downloads`, `/v1/downloads/{id}`, `/v1/downloads/{id}/peers` (remote: counts + webseed hosts only), `/v1/history/search`, `/v1/rules`, `/v1/schedule`, `/v1/settings`, `/v1/sidecars`, `/v1/events` (WS); `POST /v1/rules/test` |
| `control` | `POST /v1/downloads` (`J`), `/v1/protocols/metalink` (`J`), `/v1/protocols/torrent` (`J`), `/v1/downloads/{id}/pause|resume|cancel|refresh|verify|extract`, `/v1/downloads/pause-all`, `/v1/downloads/resume-all`; `DELETE /v1/downloads/{id}` (`delete_file` only under the root) |
| `admin` | `POST /v1/media/inspect`, `POST /v1/media/enqueue` (`J`), `PUT /v1/settings` (`J`), `POST /v1/rules` (`J`), `PUT|DELETE /v1/rules/{id}` (`J` on PUT), `PUT /v1/schedule`, `POST /v1/downloads/{id}/relink`, `DELETE /v1/sidecars/{name}`, `GET|PUT /v1/postproc/settings`, `GET|PUT /v1/network/settings`, `GET /v1/network/interfaces` |
| `local-only` | `POST /v1/sidecars/{name}/install`, `POST /v1/sidecars/{name}/check-update`, `POST /v1/sidecars/{name}/rollback`, `POST /v1/sftp/approve-host-key`, `POST /v1/sidecars/{name}/approve-path`, `POST /v1/downloads/{id}/preview`, `POST /v1/power-action`, `POST|DELETE /v1/vault/{kind}` (write-only; `GET` stays `405` everywhere), `POST /v1/daemon/shutdown`, `GET|POST /v1/remote/keys`, `DELETE /v1/remote/keys/{id8}` |

Remote callers are further limited: no `proxy` on enqueue, no `ftp`/`ftps`/`sftp`/`s3`/`hf`/`gh` downloads, refresh, extract and partial deletion only inside the root (a refresh reuses no stored headers, proxy or private-network opt-in), no private-address media URLs, plain media file names only, and `allow_private_network` / `allow_lan_peers` forced `false`.

- **Embedded Web UI (M6.3, feature `web-ui`, default OFF, implies `remote`).** `apps/web` (Svelte 5, one runtime dependency) is compiled into the daemon (`crates/dm-ipc/build.rs` generates an `include_bytes!` table from `apps/web/dist/`; no extra crate; a non-`web-ui` build neither reads nor needs `dist/`). The REMOTE router serves `GET|HEAD /`, `/index.html`, `/assets/*`, `/favicon.svg`, `/manifest.webmanifest` and `/icon-192.png`, `/icon-512.png` from that static table (exact-path lookup: no filesystem access, `..` is just a missing key) before the API pipeline; `/v1/*` is never intercepted and local IPC serves none of it. Every UI response carries `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'` (no `data:`), `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy: same-origin`, and `Cache-Control: no-store` (`public, max-age=31536000, immutable` on hashed `/assets/*`). The page signs in once with `POST /v1/auth/session` (cookie `__Host-downdeck_session`), keeps the CSRF value in JS memory only, sends `X-Downdeck-CSRF` on every state-changing call, and uses `wss://<same origin>/v1/events`. Budgets: embedded assets `<= 400,000 B`, JS gzip `<= 120,000 B`, CSS gzip `<= 20,000 B`; `downdeck-daemon --features remote,web-ui` `<= 24,000,000 B`.

**Phase 6 additive routes:** `POST|GET|DELETE /v1/auth/session` (remote), `GET /v1/downloads/{id}/peers` (`200` with `is_torrent:false` for non-torrent; peer addresses local-only), `GET|POST /v1/remote/keys` + `DELETE /v1/remote/keys/{id8}` (local IPC only). **Non-HTTP `resume`:** `POST /v1/downloads/{id}/resume` and `resume-all` now resume Metalink/torrent/SFTP/FTPS/FTP downloads from non-secret resume descriptors (`dl_resume:{id}`; credentials re-read from the vault) via `start_protocol_job`.

**Phase 6 plugin routes (local IPC only, feature `plugins`):** `GET /v1/plugins`, `POST /v1/plugins/install` `{ dir, allow_unsigned, approve_sha256? }`, `POST /v1/plugins/{id}/enable|disable`, `POST /v1/plugins/{id}/extract` `{ url }` ⇒ `{ plugin_id, output, http_calls, fuel_used }`, `DELETE /v1/plugins/{id}`. A daemon built without the feature answers `404`.

- **`downdeck --remote` (shipped in M6.2; the released CLI builds with feature `remote`, on by default).** `downdeck --remote https://nas.local:8443 [--token-env <ENV_NAME>] [--pin-sha256 <HEX>] <subcommand>` talks to the remote listener over HTTPS (typed `dm-ipc` client methods) and WSS (`status --watch`), both through one `Arc<rustls::ClientConfig>` (`aws-lc-rs`, TLS 1.3/1.2, ALPN `http/1.1`).
  - **URL:** a bare `https://host[:port]` origin only. Plaintext `http://`, other schemes, userinfo, path, query, fragment, whitespace/control characters are refused **before any socket is opened** (exit `2`).
  - **Credential:** the API key is read from the environment variable named by `--token-env` (default `DOWNDECK_REMOTE_TOKEN`); a missing/empty variable is an actionable error naming the flag. There is **no `--token` argument** (argv is visible to `ps`/Task Manager). The key is `<= 256` bytes of visible ASCII, is wrapped in `Redacted`, and is never printed to stdout, stderr, `--json`, errors or logs; passing the key itself as the `--token-env` value is refused without echoing it.
  - **Trust:** default = operating-system trust store via `rustls-platform-verifier`. `--pin-sha256 <HEX>` (64 hex digits, optionally `sha256:`-prefixed or colon-separated; valid only with `--remote`) installs `PinnedLeafCertVerifier` (P7): constant-time leaf-SHA-256 compare, `not_before <= now <= not_after` from the certificate's `TBSCertificate.validity`, and `verify_tls12/13_signature` delegated to the `aws-lc-rs` provider (a pin alone would let any holder of the public certificate impersonate the server). **There is no skip-verify flag** (`--insecure`, `--no-verify`, `--skip-tls-verify`, `--danger-accept-invalid-certs` do not exist; the former `downdeck relink --no-verify` is now `--skip-blake3`).
  - **Local-only commands** (`daemon …`, `native-host …`, `vault …`, `remote key|cert …`) fail fast under `--remote` (exit `2`, never dial); `--remote` never auto-starts a local daemon.
  - **Server-side authority is unchanged:** the scope table, `--remote-dest-root` jail and forced `allow_private_network = false` apply to the CLI exactly as to any other remote caller (`downdeck --remote … add http://127.0.0.1:9/x --allow-private-network` ⇒ `SSRF_BLOCKED`).
  - **Library entry point:** `dm_ipc::IpcClient::connect_remote(base_url, Redacted<String>, TlsPolicy)` (feature `remote-client`; `TlsPolicy::{PlatformVerifier, PinnedLeaf(LeafPin)}`; validation is synchronous, each request then dials its own verified TLS session).

### 5.3 Phase 7 — Native Streams, Provenance, Hand-Off & MCP *(locked at Gate 2; the two stream routes shipped in `M7.1`, the two sidecar routes in `M7.2`, diagnostics and recent folders in `M7.3`, saved remotes and hand-off in `M7.4b`, and receipts and signing keys in `M7.5`)*

**Additive routes (14).** No existing route changes its meaning or class. The policy table grows from 58 to 72 rows. `J` = destination jail.

| Method & Path | Class | Purpose | Request → Response |
| :--- | :--- | :--- | :--- |
| `POST /v1/streams/inspect` | `control` | Inspect an HLS or DASH stream; starts no program | `{ url, referrer_url?, headers?, proxy?, allow_private_network? }` → `{ supported, reason?, drm_protected?, kind?, variants, audio, duration_ms?, estimated_bytes? }` |
| `POST /v1/streams` | `control`, `J` | Save a stream as `.mp4` | `{ url, variant_id?, audio_id?, dest_dir?, filename?, source_title?, referrer_url?, headers?, proxy?, allow_private_network?, start_paused?, tags? }` → `201 { id, state, dedup_warning? }` |
| `POST /v1/sidecars/{name}/check-update` | `local-only` | Compare installed and latest version; `downdeck` as the name asks for the app itself | → `{ installed?, latest, minimum?, update_available, download_bytes }` |
| `POST /v1/sidecars/{name}/rollback` | `local-only` | Restore the previous version | → sidecar status |
| `GET /v1/downloads/{id}/diagnostics` | `read` | Main cause of the current speed | → `{ id, state, cause, action?, evidence }` |
| `GET /v1/folders/recent` | `read` | Up to 5 recent folders; remote callers see only folders inside the root | → `{ folders }` |
| `GET /v1/downloads/{id}/receipt` | `read` | Signed receipt | → receipt JSON without URL query |
| `GET /v1/signing-keys` | `local-only` | Approved minisign keys | → `{ items: [{ id, name, public_key, created_at }] }` |
| `POST /v1/signing-keys` | `local-only` | Approve a key | `{ name, public_key }` → `201` key entry |
| `DELETE /v1/signing-keys/{id}` | `local-only` | Remove a key | → `204` |
| `GET /v1/remotes` | `local-only` | Saved remotes, never their keys | → `{ items: [{ id, label, url, pin_sha256?, created_at }] }` |
| `POST /v1/remotes` | `local-only` | Save a remote | `{ label, url (https), api_key, pin_sha256? }` → `201` entry without the key |
| `DELETE /v1/remotes/{id}` | `local-only` | Remove a remote and its stored key | → `204` |
| `POST /v1/downloads/{id}/handoff` | `local-only` | Send a download to a remote | `{ remote_id, send_headers?: false }` → `{ handoff: { remote_id, remote_label, remote_download_id, handed_off_at }, withheld_headers }` |

- **Optional fields on existing types:** `allowed_hosts` on enqueue; a signature option on verify; metered status in `GET /v1/stats`; the metered policy and `overflow_dir` in settings. Clients send a new settings field only when the user changes it, because older daemons reject unknown settings fields.
- **Signature check (`M7.5`):** `POST /v1/downloads/{id}/verify` takes `check_signature` and `signature_path` (`J` for remote callers), and answers with `signature: { status, key_id?, key_name?, trusted_comment? }`. `status` is `none`, `verified`, `not_verified` (key not approved), `unsupported` (format) or `failed`. Only `verified` may be shown as verified. `failed` moves the download to `Failed`; a later check that passes restores it.
- **After a download (`M7.5`):** `GET /v1/downloads/{id}` has `signature?`, `postproc_status?` (`running`, `ok`, `completed_with_warnings`, `blocked`, `interrupted`) and `postproc_message?`. The order is: minisign check, before the file gets its final name; checksum file; antivirus scan; VirusTotal hash lookup; extraction; user hook; webhooks. A failed signature makes the download `Failed`, and the file never gets its final name. A failed checksum or scan, or a harmful VirusTotal result, ends the list with `blocked`: nothing is extracted and no hook or webhook runs, but the download stays `Completed`. Files beside a download are requested only from the origin that delivered it, through the transport of the job, and only when a key is approved (`.minisig`) or `sibling_checksum_autofetch` is on. The steps run for plain HTTP downloads, not for streams, `yt-dlp`, or other protocols, and not for a download that crash recovery completes.
- **`overflow_dir` (`M7.5`):** an absolute path in the settings, or `null`. It is used only when the size is known, the destination volume is too small and the overflow volume is large enough. The events report it as a `RuleApplied` event without a rule ID. For a remote caller, a folder outside `--remote-dest-root` counts as not configured.
- **Stream requests (`M7.1`):** unknown fields are refused (`400`, without echoing the body). Without `variant_id` the best supported quality is saved; without `audio_id`, the default track. Inspection answers `200` with `supported: false` and a reason for a stream that cannot be saved; enqueue answers `422` with `details.reason` (`LIMIT`, `MANIFEST`, `LIVE`, `DRM` or `UNSUPPORTED`) and creates nothing.
- **Stream refusals:** `drm_protected` is `true` only when DRM is the reason, and is left out otherwise.
- **Sidecar routes (`M7.2`):** `{name}` is `yt-dlp` or `deno`. The check downloads release metadata only and installs nothing; to update, a client sends the returned `latest` as `version` to `POST /v1/sidecars/{name}/install`. The version that was replaced is kept for one rollback, which is refused below the minimum version. Sidecar status gains `managed_install`, `below_minimum`, `minimum_version?` and `previous_version?`. `node` can be approved by path, never installed.
- **Diagnostics (`M7.3`):** `cause` is `user_speed_limit`, `schedule_speed_limit`, `rtt_bufferbloat`, `server_per_conn_cap`, `server_throttling`, `disk_backpressure`, `metered_paused`, `retries`, `low_peer_count`, `not_slow` or `unknown`. `action` is `change_speed_limit`, `change_schedule`, `resume_anyway`, `wait_for_server` or `use_faster_disk`, and is absent when there is nothing to do. `evidence` holds only numbers that the transfer measured itself; one that was not measured is absent. The answer never contains a URL, a header or a path.
- **Recent folders (`M7.3`):** folders of the newest downloads that still exist and accept files, checked within `1.5 s` together.
- **Metered connections (`M7.3`):** settings gain `pause_on_metered` (default `false`); `GET /v1/stats` gains `metered_status` (`metered`, `unmetered`, `unknown`); a download that the daemon paused for this reason has `pause_reason: "metered"`.
- **Speed limit (`M7.3`):** `global_max_bps` and the schedule now bound the sum of all HTTP downloads and native streams. `null` in `PUT /v1/settings` removes the limit; before, it was read as "not changed". Since the plan `kept-promises`, Metalink, BitTorrent (both directions), SFTP, FTP and `yt-dlp` transfers count as well, and `max_bps` limits one download.
- **Torrents (`complete-torrents`):** `magnet_or_torrent_b64` also takes a `magnet:` link; a second copy in the list or in the folder answers `409`. `seed_ratio` (`0` to `1000`, on `POST /v1/protocols/torrent` and on `resume`) says how many times the size goes to others, over all runs; `0` uploads nothing. A row gains `torrent: { activity, connected, uploaded_bytes, share_goal_bytes }` with the activity `idle`, `looking_for_peers`, `fetching_details`, `downloading` or `sharing`. A shared torrent is `Completed`; `pause` ends its sharing. Peers gain `bytes_uploaded` and `connected`. `state_changed` with equal `from` and `to` means that the row has something new to read. The network settings gain `no_dht`; the DHT is also off with a proxy, with an armed kill switch and for private torrents.
- **Logins, proxy and new versions (`everyday-essentials`):** `POST /v1/vault/site_login` takes `name:password` as the secret and the address of the site (scheme, host, port) as `label`; the settings list the sites, never the names. Without a login that the server accepts, a download fails with `UNAUTHORIZED`, and can be resumed once there is one. The network settings gain `proxy: { scheme, host, port, username? }`, with its password in the vault as `proxy_password`; servers in the own network are reached without it. `POST /v1/media/enqueue` gains `start_paused`. `POST /v1/sidecars/downdeck/check-update` tells the newest version of Downdeck and installs nothing. Settings gain `keep_awake`. A `resume` with `restart_from_zero` also takes a complete or cancelled download: it starts again as a new one, a complete file stays, and a cancelled row is replaced.
- **Remote stream requests (`RF-2`):** `allow_private_network` forced to `false`; `proxy` refused; folder, staging data and output inside `--remote-dest-root`; space check for twice the media size; headers validated by `validate_request_headers`.
- **`/v1/media/*` stays `admin`**, because those routes start `yt-dlp`.
- **Allowed hosts (`M7.4a`):** `allowed_hosts` on `POST /v1/downloads` is a list of `1` to `16` exact host names or IP addresses, without scheme, port or wildcard. The first URL and every redirect are checked before name resolution. A first URL outside the list answers `400 SSRF_BLOCKED`; a redirect outside it ends the download with `SSRF_BLOCKED`. An invalid list, or one on a download that is not `http(s)`, answers `400 INVALID_URL`. The list is kept through restarts and URL refreshes. A daemon older than `M7.4a` ignores the field, so a client that relies on it must check the daemon version first.
- **`--base-path /downdeck` (`M7.4a`):** at most `128` bytes, starting with `/`, without a final `/`, in segments of `[A-Za-z0-9._-]` other than `.` and `..`, and not `/v1` or below it. The prefix is removed exactly once, before routing, authentication and policy. Requests without it receive `404`; `GET` or `HEAD` of `/downdeck` itself is redirected (`307`) to `/downdeck/`, without the query. A credential in the query is refused with `400` before either answer, as on every other path. A proxy may instead remove the prefix itself; the daemon then runs without `--base-path`, and the proxy must redirect `/downdeck` to `/downdeck/`. `--public-origin` never contains the path.
- **`downdeck --remote https://host/downdeck` (`M7.4a`):** the path must be a valid base path; one final `/` is ignored, and any other path is refused before a connection is made.
- **Session cookie (`M7.4a`):** `__Host-downdeck_session`, or `__Host-downdeck_session_<id>` with `--cookie-suffix <id>` (`1` to `16` of `[A-Za-z0-9_-]`). Always `HttpOnly; Secure; SameSite=Strict; Path=/` without `Domain`. Daemons that share a host name need different suffixes, because cookies do not distinguish ports or paths.
- **Installable Web UI (`M7.4a`):** a static manifest and two icons, no service worker. All URLs of the page are relative to it, so the same files work at `/` and below any prefix.
- **Native messaging (`M7.2`):** the closed RPC `enqueue_stream` is added with `url`, `consent` and the optional `variant_id`, `audio_id`, `filename`, `dest_dir`, `source_title`, `referrer` and `headers`. The host always sends `allow_private_network = false` and no proxy, and accepts `dest_dir` only inside the user's own download folder. `inspect_stream` moves to `/v1/streams/inspect` and answers `supported`, `reason?`, `kind`, `drm_status`, the choices, `duration_ms?` and `estimated_bytes?`. Neither starts a program.

**`downdeck mcp`** *(local IPC only, feature `mcp`, absent from the container image)* serves MCP over standard input and output for revisions `2025-11-25` and `2026-07-28`.

| Mode | Tools |
| :--- | :--- |
| Default | `list_downloads`, `get_download`, `search_history`, `diagnose_download` |
| `--allow-write` | adds `add_download`, `pause_download`, `resume_download` |

`--allow-host <HOST>` (repeatable) limits `add_download`, including redirects; a daemon that does not report `supports_allowed_hosts` is refused then. Results contain no headers, URL queries or credentials.

**Hand-off (`M7.4b`).** The local daemon sends `url`, `filename` and `expected_checksum`, and request headers only when that request sets `send_headers: true`; the answer names the headers that were left out. It adds an `idempotency_key` (at most `128` printable ASCII characters) to the enqueue request. A daemon that has seen the key for the same URL answers with the existing job, and with `409` for another URL, so repeating a hand-off after a lost answer creates no second job. The local job is marked, and paused, only after the remote accepted it. Refused with `409`: BitTorrent, Metalink, `ftp`, `sftp`, stream and media jobs, jobs with a password from the vault, and jobs with `allowed_hosts`, because the remote would not know the limit.

---

## 6. `dm-cli` (`downdeck`) Command Surface (Phase 1 MVP)

Canonical binary names (locked in Stage 0B review to avoid POSIX `/bin/ed` collision):
- **CLI Binary:** `downdeck`
- **Daemon Binary:** `downdeck-daemon`
- **Phase 3 Native Messaging Host:** `downdeck-native-host` (contract: §5.1; registration CLI: §5.1.1)

### Global Flags
- `--portable <DIR>` — Force portable mode rooted at `<DIR>` (auto-detected if `.portable` exists next to executable, or via the `DOWNDECK_PORTABLE` environment variable — see doc 05 §portable mode)
- `--json` — Emit deterministic machine-readable JSON output (for scripting/CI/automation)
- `--quiet` / `-q` — Suppress progress bars; output IDs/errors only
- `--no-autostart` — Fail instead of auto-spawning `downdeck-daemon` if stopped
- `--remote <https-URL>` *(Phase 6 M6.2, feature `remote`)* — Target a remote authenticated daemon over HTTPS + WSS instead of local IPC (see §5.2). Companion flags (valid only with `--remote`): `--token-env <ENV_NAME>` (env var holding the API key, default `DOWNDECK_REMOTE_TOKEN`; there is no `--token`) and `--pin-sha256 <HEX>` (pin one self-signed leaf; no skip-verify flag exists).

### Subcommands
| Command | Description & Key Options |
| :--- | :--- |
| `downdeck add <URL...>` | Enqueue one or more URLs (supports `-` to read newline-separated URLs from `stdin`). Flags: `-o/--dir <PATH>`, `-f/--filename <NAME>`, `-H/--header <K:V>`, `--referer <URL>`, `--proxy <URL>`, `--checksum <ALGO:HEX>`, `--priority <normal\|sequential\|preview>`, `--max-conns <1..16>`, `--max-bps <RATE>`, `--allow-private-network`, `--paused`, `--wait` (block with live progress bar until complete). A `magnet:` link is a URL too; `--torrent <FILE>` adds a file, and `--seed-ratio <N>` shares torrents. |
| `downdeck pause <ID\|--all>` | Pause one or all active downloads cleanly (`dirty = 0`). |
| `downdeck resume <ID\|--all>` | Resume paused or retryable failed downloads (`--restart` sets `restart_from_zero: true` to recover from `RemoteFileChanged` or `LocalFileCorrupted`). `--seed-ratio <N>` shares a complete torrent, `0` ends that. |
| `downdeck remote key create --label <L> --scope read\|control\|admin` / `list` / `revoke <id8>` | *(Phase 6, M6.1, local IPC only; refused under `--remote`)* Manage remote API keys; the secret is printed once. Revocation over local IPC evicts the verified-key cache **and** every cookie session of that key on the very next remote request. |
| `downdeck remote cert generate --out-cert <PEM> --out-key <PEM> [--san <NAME>…] [--force]` | *(Phase 6, M6.1)* Self-signed ECDSA P-256 TLS cert/key via `rcgen` (`aws_lc_rs`, zero `ring`); key `0600`/owner-only; prints the colon-separated SHA-256 fingerprint accepted verbatim by `--pin-sha256`. |
| `downdeck tui` | *(Phase 6, M6.4, feature `tui`, on in the released CLI)* Terminal UI (`ratatui` + `crossterm`) over local IPC or `--remote` (same `IpcClient`, so `--token-env` / `--pin-sha256` apply). Keys: `j/k`/arrows move, `g/G`/`Home/End`, `d`/`Enter` details + peers, `a` add URL (http/https), `/` search history, `p`/`r`/`c` pause/resume/cancel, `P`/`R` pause-all/resume-all, `x` remove (confirm), `?` help, `q`/`Ctrl+C` quit. Refuses to run unless stdin **and** stdout are TTYs (exit `2`, no escape bytes written). Every server-supplied string is sanitized (CSI/OSC/DCS/APC sequences, C0/C1 and bidi controls removed). Live `/v1/events` with `250 ms..5 s` reconnect backoff and a resync on `Lagged`; redraw `<= 10 Hz`; a `403` (read-only key) is shown as a footer notice. All colours come from one theme that is legible on light and dark terminals; a `NO_COLOR` that is not empty turns every colour off, and bold and reversed text and the labels stay. |
| `downdeck peers <ID>` | *(Phase 6, M6.4)* Swarm view of a BitTorrent download: peer count, byte totals, web seeds by host; peer addresses only over local IPC (`peers_redacted` over `--remote`). `--json` prints the raw response. |
| `downdeck plugin list` / `install <DIR> [--allow-unsigned] [--yes]` / `enable\|disable\|remove\|verify <ID>` / `extract <ID> <URL>` | *(Phase 6, M6.6–M6.7, local IPC only)* Manage and run WASM plugins executed by the out-of-process `downdeck-plugin-host`. `install` without `--yes` only shows what the package asks for; `extract` is the only way an `extract` hook runs. Needs a daemon built with `--features plugins`. |
| `downdeck add --curl -` | *(Phase 7, `M7.3`)* Read one `curl` command from standard input. It is never accepted as an argument (exit `2`). `-o` is used only as a plain file name; `-u`, `@file`, `-K` and request bodies are refused. Ignored options, and headers with which a browser describes its own connection, are named on standard error. |
| `downdeck mcp [--allow-write] [--allow-host <HOST>…]` | *(Phase 7, `M7.4b`, local IPC only; refused with exit `2` under `--remote`)* MCP server on standard input and output (see §5.3). `--allow-host` needs `--allow-write`. |
| `downdeck stream inspect <URL>` / `downdeck stream add <URL>` | *(Phase 7, `M7.1`)* Inspect or save an HLS or DASH stream with the native engine. Both take `-H/--header`, `--referer`, `--proxy`, `--allow-private-network`; `add` also takes `--variant <ID>`, `--audio <ID>`, `-o/--dir`, `-f/--filename` and `--wait`. |
| `downdeck why <ID>` | *(Phase 7, `M7.3`)* Explain the current speed of a download, with the measurements and at most one action. `--json` prints the raw response. Works with `--remote`. |
| `downdeck receipt export <ID> <PATH>` / `receipt verify <RECEIPT> [--file <PATH>] [--signer <HEX>]` | *(Phase 7, `M7.5`)* Signed receipts. `export` never replaces a file. `verify` needs no daemon; it exits with an error if the receipt or the file was changed, or if its signer is neither this installation nor the fingerprint given with `--signer`. The desktop app runs the same check with `downdeck-daemon verify-receipt --json [--file=<PATH>] [--signer=<PUBLIC KEY>] -- <RECEIPT>`, which opens no database and no port. |
| `downdeck signing-key list` / `add <NAME> <KEY>\|--file <PATH>` / `remove <ID>` | *(Phase 7, `M7.5`, local IPC only; refused with exit `2` under `--remote`)* Approved minisign keys. `downdeck verify <ID> --signature` or `--minisig <PATH>` checks a signature. |
| `downdeck remotes list\|add\|remove` / `handoff <ID> <REMOTE> [--send-headers]` | *(Phase 7, `M7.4b`, local IPC only; refused with exit `2` under `--remote`)* Saved remotes and hand-off. `add <LABEL> <URL>` reads the API key from `--key-env <NAME>` or `--key-stdin`, never from an argument, and pins a self-signed certificate with `--cert-sha256 <HEX>`. |
| `downdeck sidecar check-update\|update\|rollback <NAME>` | *(Phase 7, `M7.3`, local IPC only; refused with exit `2` under `--remote`)* Explicit sidecar updates. `update` shows the version and size and asks first; `--yes` skips the question, and without a terminal it is required. |
| `downdeck cancel <ID>` | Cancel download and remove `.ddpart` (`--keep-partial` optional). |
| `downdeck remove <ID>...` | Take downloads out of the list. Complete files stay; `--trash` moves them to the recycle bin, `--delete-files` deletes them for good. |
| `downdeck refresh <ID> <NEW_URL>` | Trigger 1-Click Smart Refresh with a newly signed URL + optional `-H` headers. |
| `downdeck relink <ID> <NEW_PATH>` | Update a `Missing` history entry to its relocated file path (verifying `BLAKE3` by default; `--skip-blake3` trusts the file as-is). |
| `downdeck status [ID]` | Show live daemon summary or single-download live segment progress (`--watch` streams WebSocket updates). |
| `downdeck list` | List downloads (`--state <STATE>`, `--category <CAT>`, `--limit <N>`). |
| `downdeck search <QUERY>` | Run `< 50 ms` FTS5 full-text search across permanent download history (`--presence <present\|missing\|relocated>`). |
| `downdeck inspect <ID>` | Display full metadata, headers summary (redacted), checksums, MOTW status, and segment map. |
| `downdeck verify <ID>` | Re-compute and verify file integrity (`--expected <ALGO:HEX>`). |
| `downdeck native-host <install\|uninstall\|status>` *(Phase 3)* | Explicit, opt-in Native Messaging registration (see §5.1.1); never runs implicitly. |
| `downdeck daemon <start\|stop\|status>` | Explicitly manage background daemon (`start --foreground` for systemd/Docker/debugging). |
