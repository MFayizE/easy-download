## RENAMED Requirements

- FROM: `### Requirement: Zero Persistent Content Scripts`
- TO: `### Requirement: Page Scripts Only After a Gesture or a Grant`

## MODIFIED Requirements

### Requirement: Page Scripts Only After a Gesture or a Grant
The extension SHALL inject the link collector into a page only through `scripting.executeScript` on a user gesture (context-menu item, toolbar action, or command) under `activeTab`, using a bundled static function in the isolated world that returns data by value, modifies nothing, leaves no listener, and never posts to the page. The manifest MUST declare no `content_scripts`. Only the button on videos MAY run without a gesture, after a grant.

#### Scenario: Idle pages are untouched
- **WHEN** the user has not allowed access to sites, or has switched the button on videos off, and does not invoke the extension
- **THEN** no extension script MUST be started in any page

#### Scenario: Context-menu click grants activeTab
- **WHEN** the user selects "Capture all links on this page…"
- **THEN** `executeScript` MUST succeed on that tab without any host permission granted, on both Chromium and Firefox

#### Scenario: Collection is capped and inert
- **WHEN** a page contains `20,000` anchors
- **THEN** at most `5,000` links MUST be returned, each URL `<= 8 KiB` and each text `<= 256` characters, and the page DOM MUST be unchanged
