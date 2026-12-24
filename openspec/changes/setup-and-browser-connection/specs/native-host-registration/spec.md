## ADDED Requirements

### Requirement: Connected Means a Contact of the Extension
When a browser starts the registered connector for an allowed extension, the connector SHALL note the time for this browser in its own data folder. The Desktop Settings panel MUST show "Connected" only after such a contact, and otherwise that the extension is missing. The note MUST contain no address, file name or ID, and disconnecting MUST remove it.

#### Scenario: Registered without an extension
- **WHEN** the user connects a browser that has no Downdeck extension
- **THEN** the panel MUST show "Waiting for the extension" and say what to do next

#### Scenario: Extension reaches the connector
- **WHEN** the extension has started the connector and the window gets the focus again
- **THEN** the panel MUST show "Connected" and when the extension was last there

#### Scenario: Refused caller
- **WHEN** the check of the caller fails
- **THEN** nothing MUST be noted

### Requirement: Only Browsers That Can Work Are Offered
The panel SHALL list the browsers of this computer first and the others in a folded list, also when an entry for them exists. A browser whose extension the build cannot accept MUST be shown as "Not available yet" and MUST NOT be offered for connecting.

#### Scenario: Build without store IDs
- **WHEN** no Chromium extension ID is compiled in
- **THEN** Chrome, Edge, Brave and Chromium MUST NOT have a button for connecting

### Requirement: Shared Entries Are Named
Before the panel removes an entry that more than one browser of this computer uses, it SHALL name all of them and ask.

#### Scenario: Chrome and Brave on Windows
- **WHEN** both browsers are there and the user disconnects one of them
- **THEN** the panel MUST say that both are disconnected, and MUST remove nothing before the user agrees
