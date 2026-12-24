## ADDED Requirements

### Requirement: The Application Helps to Add the Extension
For a browser that is connected but has no contact of the extension, the Desktop Settings panel SHALL offer to add the extension: from the store when a page for this browser is compiled in, and otherwise, for Chromium-family browsers, with a guide. The guide MUST write the carried extension into the data folder only when the user asks for the folder, and MUST show success as soon as the extension has reached the connector. No command SHALL accept a path or an address from the web view.

#### Scenario: Browser without a store page
- **WHEN** the user connects Chrome and no store page exists
- **THEN** the guide MUST show the address of the extensions page, the switch for developer mode and a button for the folder

#### Scenario: Extension starts to work
- **WHEN** the extension reaches the connector while the guide is open
- **THEN** the guide MUST say that the browser is connected

#### Scenario: Firefox without a store page
- **WHEN** no store page for Firefox is compiled in and its extension has never reached the connector
- **THEN** the panel MUST show "Not available yet"

### Requirement: Updates Reach the Extension That Was Added by Hand
At its start the application SHALL bring an existing folder of the extension and the allowed extensions in its own manifests to its version. It MUST NOT create the folder by itself and MUST NOT change manifests of another program. The extension SHALL load itself again when its code and its manifest have different versions, and at most once for each pair of versions.

#### Scenario: Browser restarts after an update
- **WHEN** the application was updated and the browser starts again
- **THEN** the background script of the new version MUST run
