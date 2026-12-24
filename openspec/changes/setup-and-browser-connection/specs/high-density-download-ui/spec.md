## ADDED Requirements

### Requirement: First Steps Until a Browser Works
While no browser has reached Downdeck, the main window SHALL show the next step for the browser, in the empty list as a card and otherwise as one line above the list. It MUST go away as soon as a browser works or the user dismisses it, and MUST NOT appear when no browser can be connected yet. It MUST name only browsers of this computer when there are any, and MUST make clear that one of them is enough.

#### Scenario: First download without a browser
- **WHEN** the user has added a download by hand and no browser is connected
- **THEN** the line above the list MUST offer to connect a browser

#### Scenario: Browser works
- **WHEN** the extension has reached Downdeck and the window gets the focus
- **THEN** the line MUST be gone

#### Scenario: Browser works while the window stays in view
- **WHEN** the extension has reached Downdeck and the window gets no new focus
- **THEN** the line MUST be gone within `15 s`
