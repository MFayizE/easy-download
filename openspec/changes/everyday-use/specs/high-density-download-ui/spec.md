## MODIFIED Requirements

### Requirement: Virtualized 50,000-Row Queue and History Table
The queue and history views SHALL render through `@tanstack/svelte-virtual` with fixed `34–36 px` rows, a sticky sortable header, multi-select, keyboard navigation (arrows, `Space`, `Enter`, `Delete`), and a context menu. Scrolling a 50,000-row dataset MUST sustain `60 fps` with at most 40 live row elements and a windowed data cache.

#### Scenario: Scroll performance at 50,000 rows
- **WHEN** a scripted scroll runs over 50,000 seeded rows in the packaged app on each Tier-1 OS
- **THEN** the p95 frame time MUST be at most `16.7 ms` with no more than `1 %` of frames above `33 ms`, recorded verbatim

#### Scenario: DOM and data stay bounded
- **WHEN** the table is scrolled from the first row to the last
- **THEN** no more than 40 row elements and no more than 3 viewport-heights of row data plus the selection MUST be held at any time

#### Scenario: Keyboard-only operation
- **WHEN** only the keyboard is used to move focus, select rows, pause with `Space`, open a complete file or the Inspector of any other download with `Enter`, and remove with `Delete`
- **THEN** every action MUST work, focus MUST remain visible and unobscured by the sticky header or drawer, and `Delete` MUST NOT remove files from disk

## ADDED Requirements

### Requirement: Opening Files From the List
A double click or `Enter` on a complete download whose file is present SHALL open the file through `open_file`. On every other download it SHALL show the Inspector. The menu of a row SHALL offer the details of a single download.

#### Scenario: File that is gone
- **WHEN** the user double-clicks a complete download whose file is `Missing`
- **THEN** no file MUST be opened, and the Inspector MUST offer to locate the file

### Requirement: Reasons and States in the Row
A row that failed, waits for a new try or needs a new link SHALL show the short reason under the name, and the complete one as its title. A complete download with a missing file SHALL show "File missing" instead of "Completed".

#### Scenario: Failed download
- **WHEN** a download fails
- **THEN** the row and the message in the window MUST name the reason without the technical part

### Requirement: Narrow Windows Keep the State Visible
When the visible columns do not fit, the list SHALL leave out columns in this order until they fit: destination, category, added, protocol, ETA, speed, size. Name, progress and state MUST stay, and the saved column choice MUST NOT change.

#### Scenario: Smallest window
- **WHEN** the window is `720 px` wide with the default columns
- **THEN** the list MUST NOT scroll sideways, and the state of every row MUST be visible

### Requirement: Links Dropped on the Main Window
The main window SHALL accept dropped links and open the "Add download" dialog with them. Nothing MUST be enqueued without a confirmation.

#### Scenario: Dropped file
- **WHEN** a file is dropped on the main window
- **THEN** the window MUST NOT navigate, and a message MUST say that only links can be dropped
