## ADDED Requirements

### Requirement: Extension Carried by the Application
Release builds of the desktop application SHALL carry the production build of the Chromium extension. Its manifest MUST differ only by the public `"key"` from `apps/extension/manual/manual-public-key.txt`. Gate R-8 MUST fail on any other difference and on another key.

#### Scenario: Release without the extension
- **WHEN** the desktop application is built with `DOWNDECK_REQUIRE_EXTENSION` and the extension was not built
- **THEN** the build MUST fail

#### Scenario: Carried copy differs from the store build
- **WHEN** a permission in the manifest of the carried copy differs from the production build
- **THEN** gate R-8 MUST fail

### Requirement: Manual Extension ID
`MANUAL_EXTENSION_IDS` SHALL be exactly the ID derived from the manual public key, and MUST differ from the development and store IDs. The private half of the key MUST NOT be stored anywhere. Store packages MUST NOT contain a `"key"`.

#### Scenario: Another key
- **WHEN** the ID in `ids.rs` does not belong to the committed manual key
- **THEN** gate R-8 MUST fail
