# daemon-ipc-and-cli Specification

## Purpose

Provide an OS-ACL-isolated local HTTP + WebSocket IPC server (`dm-ipc`, `downdeck-daemon`) over Unix Domain Sockets and custom Windows Named Pipes with constant-time bearer authentication, single-instance graceful lifecycle management, and a thin `downdeck` CLI client.

## Requirements

### Requirement: OS-Secured Local IPC Transport (UDS & Custom Windows `NamedPipeListener`)
`downdeck-daemon` MUST NOT bind an unauthenticated localhost TCP port locally. Unix SHALL use `0600` UDS in a `0700` dir (`sun_path` > 96-byte safe); Windows SHALL use a custom `NamedPipeListener` (`axum::serve::Listener`) on `\\.\pipe\downdeck-<sid_hash>-<std|port_hash>` with SDDL `D:(A;;GA;;;<USER_SID>)`, `reject_remote_clients(true)`, RAII `LocalFree`, transient backoff, and immediate next-pipe rotation.

#### Scenario: 50 concurrent client burst hits zero ERROR_PIPE_BUSY failures
- **WHEN** 50 concurrent CLI/IPC clients simultaneously call `GET /v1/health` against `downdeck-daemon` on Windows Named Pipes or Unix UDS
- **THEN** all 50 requests MUST succeed with `200 OK` without `ERROR_PIPE_BUSY` exhaustion or CPU busy-spinning

#### Scenario: Multiple portable instances on one Windows user do not collide
- **WHEN** two portable daemons launch from different directories under the same Windows account
- **THEN** their Named Pipe names MUST differ via `<sha256_12(canonical_portable_root)>` and operate independently

### Requirement: Defense-in-Depth 256-Bit Bearer Token Authentication
On startup, `downdeck-daemon` SHALL generate a 256-bit CSPRNG hex bearer token, write it atomically with `0600` (Unix) / current-user DACL (Windows) to `<run_dir>/daemon.token`, and require `Authorization: Bearer <token>` verified in constant time on all `/v1/*` HTTP and WebSocket endpoints while rejecting unexpected browser `Origin` headers.

#### Scenario: Missing or wrong bearer token is rejected
- **WHEN** a local client calls `GET /v1/downloads` or upgrades `GET /v1/events` without the valid session bearer token
- **THEN** `downdeck-daemon` MUST respond with `401 Unauthorized` and a structured `ErrorEnvelope`

### Requirement: Versioned `/v1/...` API, Throttled WebSocket Events & Graceful Shutdown
`dm-ipc` SHALL expose `/v1/health`, `/v1/daemon/shutdown`, `/v1/downloads` (CRUD, `pause`, `resume { restart_from_zero }`, `cancel`, `refresh`, `relink`, `verify`), `/v1/history/search`, `/v1/rules`, `/v1/settings`, and `/v1/events` WebSocket (`100 ms` coalesced `ProgressBatch` + `Lagged` recovery). Graceful shutdown MUST flush buffers, `sync_data`, commit `Paused` (`dirty = 0`), truncate WAL, and exit within `5 s`.

#### Scenario: Graceful shutdown leaves zero dirty downloads
- **WHEN** `downdeck daemon stop` is called while 2 multi-segment downloads are actively transferring
- **THEN** `downdeck-daemon` MUST cleanly pause both downloads with `dirty = 0`, truncate WAL, remove `daemon.token`, and exit `0` within `5 s`

#### Scenario: Duplicate URL or content hash emits dedup_warning on enqueue
- **WHEN** `POST /v1/downloads` enqueues a URL matching an existing `original_url` (or completed `computed_blake3` match) in permanent history
- **THEN** `downdeck-daemon` SHALL return `201 Created` including `dedup_warning { existing_id, final_path }` so clients can alert the user before redundant transfers

### Requirement: Thin `downdeck` CLI Command Surface
The `downdeck` binary SHALL connect over local UDS / Named Pipe using `dm-ipc` (`client` feature: `hyper` + `tokio-tungstenite`, zero `reqwest`), auto-start `downdeck-daemon` unless `--no-autostart` is passed, and implement `add` (including stdin `-` piping and `--wait`), `pause`, `resume` (`--restart`), `cancel`, `refresh`, `relink`, `status` (`--watch`), `list`, `search`, `inspect`, `verify`, and `daemon <start|stop|status>` with `--portable`, `--json`, and `--quiet`.

#### Scenario: End-to-end CLI workflow downloads, verifies, and searches history
- **WHEN** a user runs `downdeck add <url> --wait --json` followed by `downdeck search <stem> --json` and `downdeck verify <id>`
- **THEN** `downdeck` SHALL auto-start `downdeck-daemon`, complete the download, return valid JSON outputs, find the item in FTS5 history, and verify its BLAKE3 integrity

### Requirement: Additive `/v1` Sidecar, Media, Extraction, Vault, and Post-Processing Endpoints
The daemon IPC server MUST expose additive `/v1` routes for Phase 4 features without breaking existing Phase 1–3 contracts and MUST NEVER return stored vault secrets over any endpoint.

#### Scenario: Vault write-only endpoints never return plaintext secrets
- **WHEN** a client sets a secret via `POST /v1/vault/{kind}` or clears it via `DELETE /v1/vault/{kind}`
- **THEN** the response confirms presence/kind only and NEVER echoes the plaintext secret or writes it to SQLite.

#### Scenario: Media inspect, enqueue, extract, preview, and sidecar routes validate inputs fail-closed
- **WHEN** clients call `GET /v1/sidecars`, `POST /v1/sidecars/{name}/install`, `POST /v1/sidecars/{name}/approve-path`, `DELETE /v1/sidecars/{name}`, `POST /v1/media/inspect`, `POST /v1/media/enqueue`, `POST /v1/downloads/{id}/extract`, `POST /v1/downloads/{id}/preview`, or `GET/PUT /v1/postproc/settings`
- **THEN** requests enforce bearer authentication, strict `deny_unknown_fields`, SSRF-safe URL validation (`allow_private_network = false` for manifest/webhook/VT), explicit license consent for GPL FFmpeg, and media-only verification for `preview`.

### Requirement: Additive Phase 5 Multi-Protocol IPC Endpoints and 3-Layer Vault Allowlist
The daemon HTTP/WS `/v1` API and `downdeck` CLI SHALL add endpoints (`POST /v1/protocols/metalink`, `POST /v1/protocols/torrent`, `POST /v1/sftp/approve-host-key`, `GET/PUT /v1/network/settings`, `GET /v1/network/interfaces`) for Metalink, BitTorrent, SFTP host-key approval, and DoH/NIC settings, and SHALL sync the 8 new write-only vault kinds across `dm-daemon`, `dm-ipc/src/client.rs`, and `apps/desktop/src-tauri/src/commands.rs`.

#### Scenario: Vault allowlist rejects unknown or traversal kinds at every layer
- **WHEN** a caller supplies `../s3_secret_key` or an unlisted vault kind to `dm-ipc`, Tauri `vault_set_secret`, or `/v1/vault/{kind}`
- **THEN** the request is rejected before any secret storage or IPC URL interpolation occurs

#### Scenario: All 8 Phase 5 vault kinds remain strictly write-only
- **WHEN** `s3_secret_key` or `hf_token` is stored via `/v1/vault/{kind}`
- **THEN** no read endpoint, SQLite column, or log line returns the secret value

### Requirement: Unified Task Registry for Non-HTTP Transfers
Metalink, BitTorrent and direct SFTP/FTPS/FTP tasks MUST be registered in the same running-task registry as HTTP downloads (cancellation token, pause flag, join handle; removed on completion/error/cancel) so `pause`, `pause_all`, `cancel`, `delete`, VPN kill-switch and graceful shutdown reach them. A multi-file Metalink MUST complete as one download after all files finish, with `total_bytes` aggregated.

#### Scenario: Cancel and kill-switch stop an in-flight Metalink
- **WHEN** a Metalink transfer is streaming and the client calls `cancel` (or the kill-switch trips)
- **THEN** the mirror connection closes, `active_downloads` returns to `0`, and the state is `Cancelled` (or `Paused` for the kill-switch) and never overwritten by the stopped task

### Requirement: Daemon-Side Input Validation for Protocol Requests
The daemon MUST itself reject (`400`) `seed_ratio` that is `NaN`, infinite or negative, base64 `.torrent` payloads above `24 MiB` or with mid-stream `=` padding, inline Metalink input above `1 MiB`, and `bind_interface` values above `128` bytes or containing control characters, before allocating buffers or persisting state.

#### Scenario: Hostile IPC payloads are refused by the daemon
- **WHEN** an IPC client sends `seed_ratio = -1`, `TQ==TQ==` as the torrent payload, or a `129`-byte `bind_interface`
- **THEN** each request fails with `400` and no download or setting is stored

### Requirement: Non-HTTP Resume via Non-Secret Resume Descriptors
`POST /v1/downloads/{id}/resume` and `resume-all` MUST resume Metalink, torrent, SFTP, FTPS and FTP downloads through `start_protocol_job` using a persisted non-secret descriptor and vault credentials at resume time. Descriptors MUST never contain credentials, cookies or tokens and MUST be scrubbed on cancel, delete and completion.

#### Scenario: Paused non-HTTP download resumes
- **WHEN** a paused SFTP, FTPS, FTP, Metalink or torrent download is resumed
- **THEN** it re-enters the shared running registry and completes from its `.ddpart` or verified-piece offset

#### Scenario: Kill-switch pause is resumable
- **WHEN** a non-HTTP download is paused by the VPN kill-switch and the interface recovers
- **THEN** `resume` continues it

#### Scenario: Resume data holds no secret
- **WHEN** DB, WAL, SHM and the resume directory are scanned after resume
- **THEN** no vault sentinel or credential appears

#### Scenario: Corrupt descriptor fails cleanly
- **WHEN** a descriptor is missing or corrupted
- **THEN** the download becomes `Failed` with `INTERNAL_ERROR` and the daemon does not panic

### Requirement: Read-Only Peers Endpoint
`GET /v1/downloads/{id}/peers` MUST return connected peer and webseed counts plus per-webseed host for a torrent, MUST expose peer IP addresses only to local IPC callers, and MUST be `read` scope remotely.

#### Scenario: Remote caller sees no peer IPs
- **WHEN** a remote `read` key requests peers
- **THEN** the response has counts and webseed hosts but no peer addresses

#### Scenario: Non-torrent download
- **WHEN** peers are requested for an HTTP download
- **THEN** the response is `200` with `is_torrent: false` and no peers

### Requirement: Local-Only Plugin Routes and CLI
A daemon built with feature `plugins` MUST serve `GET /v1/plugins`, `POST /v1/plugins/install`, `POST /v1/plugins/{id}/enable|disable|extract` and `DELETE /v1/plugins/{id}` on local IPC only, with matching `downdeck plugin list|install|enable|disable|extract|remove|verify` commands. All plugin routes MUST be classed local-only, and a daemon built without the feature MUST answer them with an error and start no plugin process.

#### Scenario: Absent remotely
- **WHEN** any `/v1/plugins*` route is requested on the remote listener
- **THEN** the response is `404`

#### Scenario: Plugin output is sanitized
- **WHEN** `downdeck plugin extract` prints plugin output
- **THEN** terminal control characters are removed

### Requirement: Auth Session and Remote Key Routes
The API MUST add `POST|GET|DELETE /v1/auth/session` (remote listener) and `GET|POST /v1/remote/keys` plus `DELETE /v1/remote/keys/{id8}` (local IPC only), each listed in the scope table with the classes defined in the Phase 6 design.

#### Scenario: Key routes absent remotely
- **WHEN** `/v1/remote/keys` is requested on the remote listener
- **THEN** it is not served

#### Scenario: Session logout clears the cookie
- **WHEN** `DELETE /v1/auth/session` succeeds
- **THEN** the server-side session is destroyed and the cookie is expired

### Requirement: Native Stream Routes
The daemon SHALL provide `POST /v1/streams/inspect` and `POST /v1/streams` for the native engine. Neither MUST start another program. Inspection SHALL return qualities, audio tracks, duration, an estimated size when known, and either support or a specific refusal reason. A refusal because of DRM SHALL be marked with `drm_protected`.

#### Scenario: Inspect and enqueue
- **WHEN** a client inspects a supported stream and enqueues one returned quality and audio track
- **THEN** one download is created with the normal states, events, pause, resume and cancel

#### Scenario: Only the address is given
- **WHEN** a client sends only `url` and leaves out `variant_id`, `audio_id`, `source_title`, `filename`, `dest_dir`, `referrer_url`, `headers`, `proxy`, `allow_private_network` and `start_paused`
- **THEN** the request is valid, and the best supported quality and the default audio track are saved

#### Scenario: Unsupported stream
- **WHEN** a client enqueues a DRM-protected or live stream
- **THEN** the response is a typed error and no download is created

#### Scenario: Unknown field
- **WHEN** either request contains an unknown field
- **THEN** the response is `400` and nothing is fetched

### Requirement: Additive Phase 7 Routes
The daemon SHALL add `POST /v1/sidecars/{name}/check-update`, `POST /v1/sidecars/{name}/rollback`, `GET /v1/downloads/{id}/diagnostics`, `GET /v1/folders/recent`, `GET /v1/downloads/{id}/receipt`, `GET|POST /v1/signing-keys`, `DELETE /v1/signing-keys/{id}`, `GET|POST /v1/remotes`, `DELETE /v1/remotes/{id}` and `POST /v1/downloads/{id}/handoff`. Existing routes, fields and access classes MUST keep their meaning. New fields on existing types MUST be optional.

#### Scenario: Sidecar update check and rollback
- **WHEN** a remote caller of any scope uses either sidecar route
- **THEN** the response is `404`, as for every local-only route

#### Scenario: Older client
- **WHEN** a client from the previous release uses the new daemon
- **THEN** every request that worked before still works

#### Scenario: Older daemon
- **WHEN** a new client changes an old setting on a daemon from the previous release
- **THEN** the request contains no new field and succeeds

#### Scenario: Unknown identifier
- **WHEN** a new route receives an identifier that does not exist
- **THEN** the response is `404` with the standard error envelope

### Requirement: Host-Limited Enqueue
An enqueue request for `http` or `https` MAY contain a list of `1` to `16` allowed hosts. When it does, the daemon MUST refuse the initial URL and every redirect whose host is not an exact match.

#### Scenario: Redirect leaves the list
- **WHEN** an allowed host redirects to a host that is not in the list
- **THEN** the download fails before contacting that host

### Requirement: Phase 7 CLI Commands
`downdeck` SHALL add `add --curl -`, `mcp`, `stream inspect|add`, `why <ID>`, `receipt export|verify`, `signing-key list|add|remove`, `remotes list|add|remove`, `handoff <ID> <REMOTE>`, and `sidecar check-update|update|rollback`. Commands for local-only routes MUST fail with code `2` under `--remote`, before connecting. A remote API key MUST be read from an environment variable or standard input, never from an argument.

#### Scenario: Local-only command under `--remote`
- **WHEN** a user runs `downdeck --remote https://nas.example signing-key list`
- **THEN** the command exits with code `2` and no connection is made

#### Scenario: Header consent in the CLI
- **WHEN** a user runs `downdeck handoff <ID> <REMOTE>` without `--send-headers`
- **THEN** no request header is sent to the remote

#### Scenario: API key as an argument
- **WHEN** a user tries to pass a remote API key as an argument to `downdeck remotes add`
- **THEN** the command is refused and explains the supported methods
