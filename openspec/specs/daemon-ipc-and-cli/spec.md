# daemon-ipc-and-cli Specification

## Purpose

Provide an OS-ACL-isolated local HTTP + WebSocket IPC server (`dm-ipc`, `ezdl-daemon`) over Unix Domain Sockets and custom Windows Named Pipes with constant-time bearer authentication, single-instance graceful lifecycle management, and a thin `ezdl` CLI client.

## Requirements

### Requirement: OS-Secured Local IPC Transport (UDS & Custom Windows `NamedPipeListener`)
`ezdl-daemon` MUST NOT bind an unauthenticated localhost TCP port locally. Unix SHALL use `0600` UDS in a `0700` dir (`sun_path` > 96-byte safe); Windows SHALL use a custom `NamedPipeListener` (`axum::serve::Listener`) on `\\.\pipe\easy-download-<sid_hash>-<std|port_hash>` with SDDL `D:(A;;GA;;;<USER_SID>)`, `reject_remote_clients(true)`, RAII `LocalFree`, transient backoff, and immediate next-pipe rotation.

#### Scenario: 50 concurrent client burst hits zero ERROR_PIPE_BUSY failures
- **WHEN** 50 concurrent CLI/IPC clients simultaneously call `GET /v1/health` against `ezdl-daemon` on Windows Named Pipes or Unix UDS
- **THEN** all 50 requests MUST succeed with `200 OK` without `ERROR_PIPE_BUSY` exhaustion or CPU busy-spinning

#### Scenario: Multiple portable instances on one Windows user do not collide
- **WHEN** two portable daemons launch from different directories under the same Windows account
- **THEN** their Named Pipe names MUST differ via `<sha256_12(canonical_portable_root)>` and operate independently

### Requirement: Defense-in-Depth 256-Bit Bearer Token Authentication
On startup, `ezdl-daemon` SHALL generate a 256-bit CSPRNG hex bearer token, write it atomically with `0600` (Unix) / current-user DACL (Windows) to `<run_dir>/daemon.token`, and require `Authorization: Bearer <token>` verified in constant time on all `/v1/*` HTTP and WebSocket endpoints while rejecting unexpected browser `Origin` headers.

#### Scenario: Missing or wrong bearer token is rejected
- **WHEN** a local client calls `GET /v1/downloads` or upgrades `GET /v1/events` without the valid session bearer token
- **THEN** `ezdl-daemon` MUST respond with `401 Unauthorized` and a structured `ErrorEnvelope`

### Requirement: Versioned `/v1/...` API, Throttled WebSocket Events & Graceful Shutdown
`dm-ipc` SHALL expose `/v1/health`, `/v1/daemon/shutdown`, `/v1/downloads` (CRUD, `pause`, `resume { restart_from_zero }`, `cancel`, `refresh`, `relink`, `verify`), `/v1/history/search`, `/v1/rules`, `/v1/settings`, and `/v1/events` WebSocket (`100 ms` coalesced `ProgressBatch` + `Lagged` recovery). Graceful shutdown MUST flush buffers, `sync_data`, commit `Paused` (`dirty = 0`), truncate WAL, and exit within `5 s`.

#### Scenario: Graceful shutdown leaves zero dirty downloads
- **WHEN** `ezdl daemon stop` is called while 2 multi-segment downloads are actively transferring
- **THEN** `ezdl-daemon` MUST cleanly pause both downloads with `dirty = 0`, truncate WAL, remove `daemon.token`, and exit `0` within `5 s`

#### Scenario: Duplicate URL or content hash emits dedup_warning on enqueue
- **WHEN** `POST /v1/downloads` enqueues a URL matching an existing `original_url` (or completed `computed_blake3` match) in permanent history
- **THEN** `ezdl-daemon` SHALL return `201 Created` including `dedup_warning { existing_id, final_path }` so clients can alert the user before redundant transfers

### Requirement: Thin `ezdl` CLI Command Surface
The `ezdl` binary SHALL connect over local UDS / Named Pipe using `dm-ipc` (`client` feature: `hyper` + `tokio-tungstenite`, zero `reqwest`), auto-start `ezdl-daemon` unless `--no-autostart` is passed, and implement `add` (including stdin `-` piping and `--wait`), `pause`, `resume` (`--restart`), `cancel`, `refresh`, `relink`, `status` (`--watch`), `list`, `search`, `inspect`, `verify`, and `daemon <start|stop|status>` with `--portable`, `--json`, and `--quiet`.

#### Scenario: End-to-end CLI workflow downloads, verifies, and searches history
- **WHEN** a user runs `ezdl add <url> --wait --json` followed by `ezdl search <stem> --json` and `ezdl verify <id>`
- **THEN** `ezdl` SHALL auto-start `ezdl-daemon`, complete the download, return valid JSON outputs, find the item in FTS5 history, and verify its BLAKE3 integrity

### Requirement: Additive `/v1` Sidecar, Media, Extraction, Vault, and Post-Processing Endpoints
The daemon IPC server MUST expose additive `/v1` routes for Phase 4 features without breaking existing Phase 1–3 contracts and MUST NEVER return stored vault secrets over any endpoint.

#### Scenario: Vault write-only endpoints never return plaintext secrets
- **WHEN** a client sets a secret via `POST /v1/vault/{kind}` or clears it via `DELETE /v1/vault/{kind}`
- **THEN** the response confirms presence/kind only and NEVER echoes the plaintext secret or writes it to SQLite.

#### Scenario: Media inspect, enqueue, extract, preview, and sidecar routes validate inputs fail-closed
- **WHEN** clients call `GET /v1/sidecars`, `POST /v1/sidecars/{name}/install`, `POST /v1/sidecars/{name}/approve-path`, `DELETE /v1/sidecars/{name}`, `POST /v1/media/inspect`, `POST /v1/media/enqueue`, `POST /v1/downloads/{id}/extract`, `POST /v1/downloads/{id}/preview`, or `GET/PUT /v1/postproc/settings`
- **THEN** requests enforce bearer authentication, strict `deny_unknown_fields`, SSRF-safe URL validation (`allow_private_network = false` for manifest/webhook/VT), explicit license consent for GPL FFmpeg, and media-only verification for `preview`.
