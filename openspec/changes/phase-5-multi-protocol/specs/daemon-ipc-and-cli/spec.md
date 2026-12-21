# daemon-ipc-and-cli Delta Specification

## ADDED Requirements

### Requirement: Additive Phase 5 Multi-Protocol IPC Endpoints and 3-Layer Vault Allowlist
The daemon HTTP/WS `/v1` API and `ezdl` CLI SHALL add endpoints (`POST /v1/protocols/metalink`, `POST /v1/protocols/torrent`, `POST /v1/sftp/approve-host-key`, `GET/PUT /v1/network/settings`, `GET /v1/network/interfaces`) for Metalink, BitTorrent, SFTP host-key approval, and DoH/NIC settings, and SHALL sync the 8 new write-only vault kinds across `dm-daemon`, `dm-ipc/src/client.rs`, and `apps/desktop/src-tauri/src/commands.rs`.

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
