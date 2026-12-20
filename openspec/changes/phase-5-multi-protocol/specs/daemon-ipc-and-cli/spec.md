# daemon-ipc-and-cli Delta Specification

## ADDED Requirements

### Requirement: Additive Phase 5 Multi-Protocol IPC Endpoints and 3-Layer Vault Allowlist
The daemon HTTP/WS `/v1` API and `ezdl` CLI SHALL add endpoints for Metalink, BitTorrent/peers, SFTP host-key approval, and DoH/NIC settings, and SHALL sync the 8 new write-only vault kinds across `dm-daemon`, `dm-ipc/src/client.rs`, and `apps/desktop/src-tauri/src/commands.rs`.

#### Scenario: Vault allowlist rejects unknown or traversal kinds at every layer
- **WHEN** a caller supplies `../s3_secret_key` or an unlisted vault kind to `dm-ipc`, Tauri `vault_set_secret`, or `/v1/vault/{kind}`
- **THEN** the request is rejected before any secret storage or IPC URL interpolation occurs

#### Scenario: All 8 Phase 5 vault kinds remain strictly write-only
- **WHEN** `s3_secret_key` or `hf_token` is stored via `/v1/vault/{kind}`
- **THEN** no read endpoint, SQLite column, or log line returns the secret value
