# tauri-desktop-shell Delta Specification

## ADDED Requirements

### Requirement: Phase 5 Multi-Protocol UI Controls with Minimal Drop-Basket Capability
The desktop shell SHALL expose a `NetworkProtocolsTab` (DoH, `bind_interface` by interface name or local IP, `vpn_kill_switch`, the 8 write-only protocol secrets, SFTP TOFU pin form) and `AddUrlDialog` SHALL accept `http(s)`, `sftp`, `ftps`, `ftp`, `s3`, `hf` and `gh` URLs. `apps/desktop/src-tauri/capabilities/drop-basket.json` MUST remain strictly unchanged at 7 minimal permissions, and `ezdl-desktop` MUST retain zero direct protocol/crypto/XML/torrent crate dependencies.

#### Scenario: SFTP host key is pinned only by explicit user action
- **WHEN** the user submits host, port and an OpenSSH public key in the TOFU form
- **THEN** the shell invokes `POST /v1/sftp/approve-host-key`, shows the resulting SHA-256 fingerprint, and a conflicting re-pin is refused with `409`

#### Scenario: Saving settings never resets an offline kill-switch target
- **WHEN** the saved `bind_interface` is not among the currently enumerated adapters or IPs
- **THEN** the dropdown still contains and selects it, labelled `[OFFLINE / NOT FOUND]`

#### Scenario: Drop Basket capability file stays minimal
- **WHEN** `check-tauri-security.mjs` runs in CI
- **THEN** `drop-basket.json` contains exactly the locked 7 minimal permissions with zero Phase 5 additions
