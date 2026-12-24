## MODIFIED Requirements

### Requirement: Manifest Gate Rules R-1 Through R-5
`scripts/check-extension-security.mjs` SHALL enforce on every built target: **R-1** `manifest_version == 3`; **R-2** the exact permission allow-list, with `webRequest` required, `cookies` optional, and `<all_urls>` only under `optional_host_permissions`; **R-3** no `content_scripts`, `externally_connectable`, `web_accessible_resources`, or required `host_permissions`; **R-4** the exact CSP; **R-5** `incognito == "not_allowed"`. Each rule MUST have negative fixtures.

#### Scenario: R-1 catches Firefox MV2
- **WHEN** a Firefox build has `manifest_version: 2`
- **THEN** the gate MUST exit non-zero naming R-1

#### Scenario: R-2 and R-3 catch widened access
- **WHEN** a fixture adds `tabs`, a required `<all_urls>`, a content script, or `web_accessible_resources`
- **THEN** the gate MUST fail naming R-2 or R-3

#### Scenario: R-5 catches incognito
- **WHEN** `incognito` is `spanning`, `split`, or absent
- **THEN** the gate MUST fail naming R-5
