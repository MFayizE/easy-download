# tauri-desktop-shell Delta Specification

## MODIFIED Requirements

### Requirement: Phase 5 Multi-Protocol UI Controls with Minimal Drop-Basket Capability
The desktop shell SHALL expose the network and protocol settings, and its add dialog SHALL accept `http(s)`, `sftp`, `ftps`, `ftp`, `s3`, `hf` and `gh` URLs. `capabilities/drop-basket.json` MUST contain exactly the 7 locked minimal permissions and `core:window:allow-start-dragging`. `downdeck-desktop` MUST retain zero direct protocol, crypto, XML and torrent crate dependencies.

#### Scenario: Network and protocol settings are complete
- **WHEN** the user opens the network and protocol settings
- **THEN** they offer DoH, `bind_interface` by interface name or local IP, `vpn_kill_switch`, the 8 write-only protocol secrets and the SFTP TOFU pin form

#### Scenario: SFTP host key is pinned only by explicit user action
- **WHEN** the user submits host, port and an OpenSSH public key in the TOFU form
- **THEN** the shell invokes `POST /v1/sftp/approve-host-key`, shows the resulting SHA-256 fingerprint, and a conflicting re-pin is refused with `409`

#### Scenario: Saving settings never resets an offline kill-switch target
- **WHEN** the saved `bind_interface` is not among the currently enumerated adapters or IPs
- **THEN** the dropdown still contains and selects it, labelled `[OFFLINE / NOT FOUND]`

#### Scenario: Drop Basket capability file stays minimal
- **WHEN** `check-tauri-security.mjs` runs in CI
- **THEN** `drop-basket.json` contains exactly the locked 7 minimal permissions and `core:window:allow-start-dragging`, and any other permission fails the check

## ADDED Requirements

### Requirement: No File Paths From the Web View
Commands added in Phase 8 that need a file SHALL open the file dialog in Rust. The web view MUST NOT send a path to them and MUST NOT receive the content of the file. One exception: it receives the fields of a receipt that is valid, to show them. A torrent file MUST be at most `18 MiB` and a Metalink file at most `1 MiB`.

#### Scenario: Path argument
- **WHEN** the web view calls such a command with a path argument
- **THEN** the argument has no effect on which file is read

#### Scenario: Receipt that is not valid
- **WHEN** the chosen receipt was edited, or its signer is unknown
- **THEN** the web view receives the reason and none of the fields

#### Scenario: Oversized file
- **WHEN** the chosen file exceeds its limit
- **THEN** the command fails before the whole file is read, and nothing is sent to the daemon

### Requirement: Receipt Verification in the Desktop Application
The desktop application SHALL verify a receipt by running its bundled daemon once with `verify-receipt`. It MUST NOT link a signature library for this and MUST NOT add a daemon route.

#### Scenario: Invalid receipt
- **WHEN** the user chooses a receipt that was edited
- **THEN** the application reports that the receipt is not valid

### Requirement: Commands That Create a Window
A command that creates a window SHALL run off the main thread. On Windows the application would otherwise wait for itself without end.

#### Scenario: Drop Basket switched on
- **WHEN** the user switches the Drop Basket on from the main window
- **THEN** the Drop Basket appears, and both windows keep answering

#### Scenario: Theme of the Drop Basket
- **WHEN** the user chooses the light or the dark theme in the main window
- **THEN** the Drop Basket uses the same theme

### Requirement: Platform Tray Icon
On macOS the tray icon SHALL be a monochrome template image. On Windows and Linux it SHALL be the coloured application tile.

#### Scenario: Dark taskbar
- **WHEN** Windows uses a dark taskbar while the application uses a light theme
- **THEN** the tray icon stays visible, because its tile has its own background
