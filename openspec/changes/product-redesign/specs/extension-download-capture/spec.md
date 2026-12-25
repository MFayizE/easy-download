## MODIFIED Requirements

### Requirement: Bypass Controls and Popup
The extension SHALL provide a global switch "Capture downloads", a switch for the present site (exact host), a pause of `10 s` for the next download from the popup or a `commands` shortcut, and a popup in the style of `docs/design/MASTER.md`. The popup SHALL show, in this order, the connection, what needs attention, videos on the page, the switches, recent downloads, and the speed with "Pause all" and "Resume all".

#### Scenario: One-shot bypass expires
- **WHEN** the pause is on and `10 s` pass without a download
- **THEN** interception MUST resume automatically

#### Scenario: Popup is operable by keyboard
- **WHEN** only the keyboard is used
- **THEN** every control MUST be reachable with a visible focus ring, switches MUST expose `role="switch"`, and state changes MUST be announced via one polite live region

#### Scenario: Another download manager acted first
- **WHEN** the item is no longer `in_progress` when re-checked
- **THEN** the extension MUST NOT enqueue it

#### Scenario: Setting refused by the browser
- **WHEN** a switch is used and the setting cannot be saved
- **THEN** the switch MUST keep showing the saved state, and the popup MUST say that it did not work
