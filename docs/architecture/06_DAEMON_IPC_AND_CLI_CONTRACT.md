# 06 — Daemon IPC, Lifecycle & CLI Contract

**Status:** Stage 0B Approved (Patched & Locked for Stage 0C)  
**Crates Covered:** `dm-protocol`, `dm-ipc` (`server` / `client` features), `dm-daemon`, `dm-cli`, `dm-platform`  
**Transport Stack:** `axum 0.8.9` + `hyper 1.13.1` + `hyper-util 0.1.21+` + `tokio-tungstenite 0.29.0` + `windows-sys 0.101.0` (Zero `reqwest`, zero `protoc`)

---

## 1. Local IPC Transport Architecture

`dm-daemon` **never** binds an unauthenticated localhost TCP port (`127.0.0.1:PORT`) in default local mode, eliminating browser CSRF, localhost DNS-rebinding, and multi-user local snooping.

### 1.1 Unix Transport (Linux & macOS — Unix Domain Sockets)
- **Socket Path:**
  - Standard Linux: `$XDG_RUNTIME_DIR/easy-download/daemon.sock` (fallback `/tmp/easy-download-<uid>/daemon.sock` with strict owner + `0700` verification).
  - Standard macOS: `~/Library/Application Support/easy-download/run/daemon.sock`.
  - Portable Mode: `<portable_root>/data/run/daemon.sock` — **Path-Length Guard:** Unix `sockaddr_un.sun_path` is limited to `104` bytes on macOS (`108` on Linux). If the portable path exceeds `96` bytes, deterministically hash the canonical portable root into `/tmp/ed-<uid>-<sha256_12>/daemon.sock` (`0700` dir).
- **OS Permissions:** Parent directory created with `0700`; socket file set to `0600` immediately upon bind.
- **Listener Integration:** `tokio::net::UnixListener` natively implements `axum::serve::Listener`.

### 1.2 Windows Transport (Custom `NamedPipeListener` Implementing `axum::serve::Listener`)
- **Pipe Name:** `\\.\pipe\easy-download-<user_sid_hash>-<mode_id>` where `<mode_id>` is `std` in standard OS mode or `port-<sha256_12(canonical_portable_root)>` in portable mode—ensuring multiple portable instances for the same Windows user never collide on pipe names.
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
| `GET /v1/downloads` | List queue / history | `?state=&category=&limit=100&cursor=` | `{ "items": [DownloadSummary], "next_cursor"?: string }` |
| `GET /v1/downloads/{id}` | Full download + segment map | *(none)* | `{ DownloadDetail, "segments": [SegmentView] }` |
| `POST /v1/downloads/{id}/pause` | Pause cleanly | *(none)* | `200 OK` `{ "id", "state": "Paused" }` |
| `POST /v1/downloads/{id}/resume` | Resume paused/failed (or restart cleanly) | `{ "restart_from_zero"?: false }` *(set `true` to recover from `RemoteFileChanged` or `LocalFileCorrupted`)* | `200 OK` `{ "id", "state": "Probing" }` |
| `POST /v1/downloads/pause-all` | Pause every queued **and** running download (durable; emits `StateChanged` per item) | *(none)* | `200 OK` `{ "affected": N }` *(Phase 2 M2.3 corrects Phase 1 behavior so queued items persist `Paused`)* |
| `POST /v1/downloads/resume-all` | Re-admit paused downloads in original queue order | `{ "restart_from_zero"?: false }` | `200 OK` `{ "affected": N }` |
| `POST /v1/downloads/{id}/cancel` | Cancel & delete `.edpart` | `{ "delete_partial"?: true }` | `200 OK` `{ "id", "state": "Cancelled" }` |
| `DELETE /v1/downloads/{id}` | Remove history entry | `?delete_file=false` | `204 No Content` |
| `POST /v1/downloads/{id}/refresh` | **1-Click Smart Refresh** | `{ "new_url", "referrer_url"?, "headers"?: {..} }` | `200 OK` `{ "id", "verified_by": "etag" \| "block0_blake3", "state": "Probing" }` or `409 Conflict` |
| `POST /v1/downloads/{id}/relink` | Re-link moved file | `{ "new_path", "verify_blake3"?: true }` | `200 OK` `{ "id", "file_presence": "Relocated", "final_path" }` |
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
    participant DB as SQLite WAL + .edpart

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
    D->>DB: Flush write buffers -> sync_data(.edpart) -> commit Paused (dirty=0)
    D->>DB: PRAGMA wal_checkpoint(TRUNCATE)
    D->>LOCK: Unlink token & socket -> release daemon.lock -> exit(0)
```

- **Crash Stale-Socket Recovery (Unix):** If `daemon.lock` is acquired cleanly by a newly starting daemon while an old `daemon.sock` file still exists on disk (left over after `SIGKILL`), `dm-daemon` safely unlinks the stale socket file before binding the new `UnixListener`.
- **Bounded Shutdown Timeout:** Graceful drain has a hard `5 s` ceiling before forcing exit (safe because crash-recovery invariants in `05_DATA_PERSISTENCE_AND_HISTORY.md` protect any in-flight bytes).

---

## 5. Forward-Compatibility Mapping (Phases 3 & 6)

### 5.1 Phase 3 — Browser Extension Native Messaging Shim (`ezdl-native-host`)
- Registered per-browser via standard Native Messaging JSON manifests (Chrome/Edge/Brave/Firefox/Zen—**zero** browser policy registry hacks).
- Implemented as an ultra-thin Rust binary (~1–2 MB) depending ONLY on `dm-protocol` + `dm-ipc` (`client`):
  - Reads 4-byte little-endian length-prefixed JSON frames from `stdin` (browser extension), translates them into authenticated `/v1/...` local IPC calls (e.g., `POST /v1/downloads`, `POST /v1/downloads/{id}/refresh`), and streams subscribed `SmartRefreshRequired` / status events back to `stdout`.
  - Auto-starts `ezdl-daemon` if not running.

### 5.2 Phase 6 — Authenticated Remote Daemon Mode (Docker / NAS / Headless)
- The **exact same** `axum::Router` from `dm-ipc` optionally binds a TLS TCP listener (`--listen-remote 0.0.0.0:8443 --tls-cert ... --tls-key ...`) when explicitly configured by the user.
- Requires dedicated long-lived hashed API keys (Argon2id/SHA-256 verified, never the ephemeral local file token), strict CORS `Origin` allowlisting for the remote Web UI, and per-IP auth rate limiting.
- `ezdl` supports `--remote https://nas.local:8443 --token-env EZDL_REMOTE_TOKEN` using the exact same `/v1/...` contract.

---

## 6. `dm-cli` (`ezdl`) Command Surface (Phase 1 MVP)

Canonical binary names (locked in Stage 0B review to avoid POSIX `/bin/ed` collision):
- **CLI Binary:** `ezdl`
- **Daemon Binary:** `ezdl-daemon`
- **Phase 3 Native Messaging Host:** `ezdl-native-host`

### Global Flags
- `--portable <DIR>` — Force portable mode rooted at `<DIR>` (auto-detected if `.portable` exists next to executable, or via the `EZDL_PORTABLE` environment variable — see doc 05 §portable mode)
- `--json` — Emit deterministic machine-readable JSON output (for scripting/CI/automation)
- `--quiet` / `-q` — Suppress progress bars; output IDs/errors only
- `--no-autostart` — Fail instead of auto-spawning `ezdl-daemon` if stopped
- `--remote <URL>` *(Phase 6 hook)* — Target remote authenticated daemon

### Subcommands
| Command | Description & Key Options |
| :--- | :--- |
| `ezdl add <URL...>` | Enqueue one or more URLs (supports `-` to read newline-separated URLs from `stdin`). Flags: `-o/--dir <PATH>`, `-f/--filename <NAME>`, `-H/--header <K:V>`, `--referer <URL>`, `--proxy <URL>`, `--checksum <ALGO:HEX>`, `--priority <normal\|sequential\|preview>`, `--max-conns <1..16>`, `--max-bps <RATE>`, `--allow-private-network`, `--paused`, `--wait` (block with live progress bar until complete). |
| `ezdl pause <ID\|--all>` | Pause one or all active downloads cleanly (`dirty = 0`). |
| `ezdl resume <ID\|--all>` | Resume paused or retryable failed downloads (`--restart` sets `restart_from_zero: true` to recover from `RemoteFileChanged` or `LocalFileCorrupted`). |
| `ezdl cancel <ID>` | Cancel download and remove `.edpart` (`--keep-partial` optional). |
| `ezdl refresh <ID> <NEW_URL>` | Trigger 1-Click Smart Refresh with a newly signed URL + optional `-H` headers. |
| `ezdl relink <ID> <NEW_PATH>` | Update a `Missing` history entry to its relocated file path (verifying `BLAKE3` by default). |
| `ezdl status [ID]` | Show live daemon summary or single-download live segment progress (`--watch` streams WebSocket updates). |
| `ezdl list` | List downloads (`--state <STATE>`, `--category <CAT>`, `--limit <N>`). |
| `ezdl search <QUERY>` | Run `< 50 ms` FTS5 full-text search across permanent download history (`--presence <present\|missing\|relocated>`). |
| `ezdl inspect <ID>` | Display full metadata, headers summary (redacted), checksums, MOTW status, and segment map. |
| `ezdl verify <ID>` | Re-compute and verify file integrity (`--expected <ALGO:HEX>`). |
| `ezdl daemon <start\|stop\|status>` | Explicitly manage background daemon (`start --foreground` for systemd/Docker/debugging). |
