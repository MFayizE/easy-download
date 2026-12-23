# stream-sniffer-and-linkgrabber-v2 Delta Specification

## ADDED Requirements

### Requirement: Popup Controls and Setup Guidance
The popup SHALL show the connection state, capture controls with accessible switches, and recent items. If the native host is missing, it SHALL tell the user to open Downdeck to finish the setup. It MUST NOT show raw error codes or timing values.

#### Scenario: Native host missing
- **WHEN** the browser cannot start the native host
- **THEN** the popup shows the setup guidance and no control reports success

#### Scenario: Switch used with a screen reader
- **WHEN** a switch has the focus
- **THEN** its role, name and state are exposed, and the space key changes it
