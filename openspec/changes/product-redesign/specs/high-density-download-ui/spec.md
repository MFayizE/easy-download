## MODIFIED Requirements

### Requirement: Virtualized 50,000-Row Queue and History Table
The queue and history views SHALL keep only the visible rows and an overscan of 10 on each side in the document, with fixed rows of `46 px` with a second line, or `34 px` without it, a sticky sortable header, multi-select with checkboxes, keyboard navigation (arrows, `Space`, `Enter`, `Delete`), and a context menu. Scrolling a 50,000-row dataset MUST sustain `60 fps` with at most 40 live row elements and a windowed data cache.

#### Scenario: Scroll performance at 50,000 rows
- **WHEN** a scripted scroll runs over 50,000 seeded rows in the packaged app on each Tier-1 OS
- **THEN** the p95 frame time MUST be at most `16.7 ms` with no more than `1 %` of frames above `33 ms`, recorded verbatim

#### Scenario: DOM and data stay bounded
- **WHEN** the table is scrolled from the first row to the last
- **THEN** no more than 40 row elements and no more than 3 viewport-heights of row data plus the selection MUST be held at any time

#### Scenario: Keyboard-only operation
- **WHEN** only the keyboard is used to move focus, select rows, pause with `Space`, open a complete file or the details of any other download with `Enter`, and remove with `Delete`
- **THEN** every action MUST work, focus MUST remain visible and unobscured by the sticky header or the details, and `Delete` MUST NOT remove files from disk

### Requirement: Narrow Windows Keep the State Visible
Progress and state SHALL be one column. When the visible columns do not fit, the list SHALL leave out columns in this order until they fit: folder, type, protocol, added, time left, size, speed. Name and status MUST stay, and the saved column choice MUST NOT change.

#### Scenario: Smallest window
- **WHEN** the window is `720 px` wide with the default columns
- **THEN** the list MUST NOT scroll sideways, and the status of every row MUST be visible

### Requirement: Ctrl+K Command Palette
`Ctrl+K` or `Cmd+K` SHALL open a command palette with adding a link, FTS5 search through `/v1/history/search`, pause or resume all, speed limits, the appearance and every setting. It MUST be fully keyboard operable and MUST NOT use blur or backdrop effects.

#### Scenario: History search latency
- **WHEN** the palette searches a `50,000`-row history
- **THEN** the daemon-reported `elapsed_ms` MUST be under `50 ms` at p95 and results MUST appear within `100 ms` at p95 end to end

#### Scenario: Quick add from the palette
- **WHEN** a URL is typed or pasted and `Enter` is pressed
- **THEN** one download MUST be enqueued through the backend and the palette MUST close with focus returned to the prior element

#### Scenario: Hostile query text is inert
- **WHEN** the query contains FTS5 operators, quotes, or control characters
- **THEN** the query MUST be passed to the daemon sanitizer unchanged and the UI MUST NOT fail or execute any client-side interpretation

#### Scenario: Setting found by another word
- **WHEN** the user types a word that describes a setting, such as "doh"
- **THEN** the palette offers the setting and opens it

### Requirement: Active-Window Memory Budget and Accessibility
With the window visible, `50,000` history rows loaded, and four active downloads, combined shell, WebView, and daemon RSS SHALL stay below `180 MB`. The UI MUST meet WCAG 2.2 AA for contrast, focus visibility, target size, and reduced motion, supporting light, dark, and forced-colors themes. The theme SHALL follow the system by default.

#### Scenario: Active RSS budget
- **WHEN** combined RSS is sampled over `60 s` in the active scenario on each Tier-1 OS
- **THEN** the maximum MUST be below `180 MB`, with the measurement and hardware recorded verbatim

#### Scenario: Contrast and focus are enforced
- **WHEN** automated checks evaluate the `30` semantic token pairs in light and dark themes (`60` checks)
- **THEN** text pairs MUST be at least `4.5:1`, focus and boundary graphics at least `3:1`, and every interactive element MUST show a visible focus ring

#### Scenario: Dark themes differ
- **WHEN** a token has a different value in the `[data-theme="dark"]` block and the `prefers-color-scheme: dark` block
- **THEN** the token test fails and names the token

#### Scenario: No forbidden visual effects
- **WHEN** the built CSS is scanned
- **THEN** it MUST contain no `backdrop-filter`, `blur(`, `linear-gradient`, or `radial-gradient`, and no remote font or script URLs

### Requirement: Seven Searchable Settings Sections
Settings SHALL have exactly seven sections: General, Speed and network, Rules and automation, Browser and video, Security, Other computers, and About. Every setting that has an effect MUST be reachable. Expert settings SHALL be in a closed section. A switch SHALL act at once; a form SHALL have a "Save" button and checkboxes.

#### Scenario: Search finds a hidden setting
- **WHEN** the user searches for the name of an expert setting
- **THEN** the result opens its section and shows it

#### Scenario: Setting that nothing reads
- **WHEN** a setting has no effect in the daemon, the shell or the window
- **THEN** it MUST NOT be shown

### Requirement: Empty State and First Run
A list without any download SHALL show one theme-aware illustration, one clear action, and below it the first steps that are still open: the browser, the folder and video sites. It MUST be possible to dismiss the steps for good, and they MUST NOT block the interface.

#### Scenario: Card dismissed
- **WHEN** the user dismisses the steps and starts the application again
- **THEN** they are not shown

#### Scenario: Filter without a result
- **WHEN** a view, a filter or a search has no result
- **THEN** one sentence says so, without the illustration

## ADDED Requirements

### Requirement: The Deck
Every window SHALL end with one bar that shows the speed, its last minute, the limit, what is running, the free space, and the commands for all downloads. A command that would change nothing MUST NOT be shown.

#### Scenario: Nothing to pause
- **WHEN** no download runs or waits
- **THEN** "Pause all" is not there

### Requirement: Bar for the Selection
With a selection, the bar above the list SHALL show the number of downloads and the actions that fit all of them, at the same height as before. Without one, it SHALL show the name of the view, its count and the filters by date and size.

#### Scenario: Two different downloads
- **WHEN** a running and a complete download are selected
- **THEN** the bar offers only actions for them, and the list does not move

#### Scenario: Filter over the whole list
- **WHEN** the user chooses "Over 100 MB" in a list of 50,000 downloads
- **THEN** the daemon answers the filter, and downloads that were not loaded before are found

### Requirement: Undo After Removing
Removing downloads from the list SHALL take effect at once and SHALL offer "Undo" for `8 s`. Deleting a file MUST ask first, and the harmless answer MUST have the focus.

#### Scenario: Removed by mistake
- **WHEN** the user presses `Delete` and then "Undo"
- **THEN** the downloads are back, and nothing was sent to the daemon
