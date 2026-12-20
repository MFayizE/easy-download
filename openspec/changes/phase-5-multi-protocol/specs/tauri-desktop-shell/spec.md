# tauri-desktop-shell Delta Specification

## ADDED Requirements

### Requirement: Phase 5 Multi-Protocol UI Controls with Minimal Drop-Basket Capability
The desktop shell SHALL expose minimal controls for SFTP unknown host-key fingerprint TOFU approval, torrent file selection and peer/WebSeed counts, and Network Settings (DoH mode/provider, `bind_interface` adapter dropdown, `vpn_kill_switch`, DHT/LSD toggles). `apps/desktop/src-tauri/capabilities/drop-basket.json` MUST remain strictly unchanged at 7 minimal permissions, and `ezdl-desktop` MUST retain zero direct protocol/crypto/XML/torrent crate dependencies.

#### Scenario: Unknown SFTP host key shows SHA-256 fingerprint confirmation
- **WHEN** the daemon reports an unpinned SFTP host key fingerprint
- **THEN** the desktop shell displays the fingerprint for explicit user confirmation and invokes `POST /v1/sftp/approve-host-key` only on approval

#### Scenario: Drop Basket capability file stays minimal
- **WHEN** `check-tauri-security.mjs` runs in CI
- **THEN** `drop-basket.json` contains exactly the locked 7 minimal permissions with zero Phase 5 additions
