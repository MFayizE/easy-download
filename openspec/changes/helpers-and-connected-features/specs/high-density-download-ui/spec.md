## ADDED Requirements

### Requirement: Start Screen
The first time that the main window opens, it SHALL show how many browsers of this computer are connected, how to connect each of the others, and which helper programs are ready. The states MUST change while the screen is open, without a new start. One button MUST lead to the application at any time, and the screen MUST NOT come again.

#### Scenario: Browser becomes connected
- **WHEN** the user adds the extension to a browser while the screen is open
- **THEN** this browser is shown as connected within `15 s`

#### Scenario: Skipped
- **WHEN** the user closes the screen without any step
- **THEN** downloads work, and the bar at the bottom still shows what is not connected

### Requirement: Connections in the Deck
The bar at the bottom SHALL show how many of the installed browsers are connected and how many helper programs are ready. A click on the browsers SHALL open "Browser and video", and a click on the helpers SHALL open their list.

#### Scenario: One of three browsers
- **WHEN** three supported browsers are installed and one has reached Downdeck
- **THEN** the bar says so, in words and not only by colour

### Requirement: Same Actions Everywhere
The menu of a row, the bar for the selection and the details SHALL offer the same actions with the same words for the same downloads. "Extract…" MUST be offered only for archives, and "Convert or cut…" only for complete video and sound files.

#### Scenario: Archive among other files
- **WHEN** the user opens the menu of a download that is no archive
- **THEN** it has no action for extracting
