# extension-release-and-security-gates Delta Specification

## ADDED Requirements

### Requirement: Declared Extension Icons
The manifest SHALL declare local PNG icons of `16`, `32`, `48` and `128` px in both `icons` and `action.default_icon`. They MUST add no permission and no web-accessible resource, and both packages MUST stay below their size limit.

#### Scenario: Icon missing from a package
- **WHEN** a declared icon is absent from the Chrome or Firefox package
- **THEN** the extension security check fails

#### Scenario: Icon exposed to pages
- **WHEN** an icon is listed as a web-accessible resource
- **THEN** the extension security check fails
