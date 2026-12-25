# high-density-download-ui Specification

## Purpose

Specify the Svelte 5 + Vite + TypeScript WebView UI (design system: `docs/design/MASTER.md`): a virtualized 50,000-row queue and FTS5 history table at `60 fps`, a throttled event bridge with `Lagged` resync, live multi-segment map, command palette, silent toast-only mode, floating drop basket, and Smart Refresh / Relink UX, within the active-window memory budget.

## Requirements

### Requirement: Virtualized 50,000-Row Queue and History Table
The queue and history views SHALL render through `@tanstack/svelte-virtual` with fixed `36–42 px` rows (`36 px` compact, `42 px` standard), a sticky sortable header, multi-select, keyboard navigation (arrows, `Space`, `Enter`, `Delete`), and a context menu. Scrolling a 50,000-row dataset MUST sustain `60 fps` with at most 40 live row elements and a windowed data cache.

#### Scenario: Scroll performance at 50,000 rows
- **WHEN** a scripted scroll runs over 50,000 seeded rows in the packaged app on each Tier-1 OS
- **THEN** the p95 frame time MUST be at most `16.7 ms` with no more than `1 %` of frames above `33 ms`, recorded verbatim

#### Scenario: DOM and data stay bounded
- **WHEN** the table is scrolled from the first row to the last
- **THEN** no more than 40 row elements and no more than 3 viewport-heights of row data plus the selection MUST be held at any time

#### Scenario: Keyboard-only operation
- **WHEN** only the keyboard is used to move focus, select rows, pause with `Space`, open the Inspector with `Enter`, and remove with `Delete`
- **THEN** every action MUST work, focus MUST remain visible and unobscured by the sticky header or drawer, and `Delete` MUST NOT remove files from disk

### Requirement: Throttled Event Bridge with Lagged Resync
The Rust backend SHALL own one `/v1/events` WebSocket, coalesce `ProgressBatch` frames to at most 10 UI updates per second, forward discrete events immediately, and on `Lagged` or reconnect perform one windowed `GET /v1/downloads` resync. The UI MUST flush updates once per animation frame and patch only visible changed rows.

#### Scenario: Lag triggers exactly one resync
- **WHEN** the daemon sends `Lagged { missed: N }`
- **THEN** the backend MUST discard pending coalesced state, issue one resync request for the current filter and window, and the UI MUST converge to daemon state

#### Scenario: Event flood does not exceed the UI budget
- **WHEN** the daemon emits `ProgressBatch` for 50 active items at the maximum rate
- **THEN** main-thread handling MUST average under `4 ms` per UI flush and the UI MUST NOT receive more than 10 progress events per second

#### Scenario: Disconnect is never shown as live
- **WHEN** the WebSocket drops
- **THEN** a Disconnected banner MUST appear within `2 s`, progress MUST stop updating, and reconnect MUST resync before the banner clears

### Requirement: Live Multi-Segment Map Inspector
The Inspector Drawer SHALL show, for the selected download, each segment as `[start, end)` with its verified cursor, active speed, the protocol badge (`H1`/`H2`/`H3`), a MOTW badge when applied, a BLAKE3 or SHA-256 verify action, and conditional Smart Refresh and Relink actions. A text table MUST provide an equivalent alternative to the graphic.

#### Scenario: Segment data matches the daemon
- **WHEN** a multi-segment download is active and the Inspector is open
- **THEN** every segment's range, verified cursor (at `1 MiB` block boundaries), and speed MUST equal the daemon's `segments` data within one update tick

#### Scenario: Conditional actions only when valid
- **WHEN** a download is `Running`
- **THEN** Smart Refresh and Relink MUST NOT be offered, and they MUST appear only for `AwaitingRefresh` and `Missing` or `Relocated` presence respectively

#### Scenario: Map is accessible
- **WHEN** a screen reader reads the Inspector
- **THEN** the segment table MUST convey all ranges and progress and the graphic MUST be hidden from assistive technology

### Requirement: Smart Refresh and Relink UX
For a download in `AwaitingRefresh` the UI SHALL present a one-click flow to supply a fresh URL and call `POST /v1/downloads/{id}/refresh`, and for a missing file a flow to call `relink`. A `409 Conflict` MUST be shown as an explicit, actionable error and MUST NOT silently restart the download.

#### Scenario: Successful refresh resumes
- **WHEN** a new URL with matching `Content-Length` and identity is submitted for an `AwaitingRefresh` download
- **THEN** the UI MUST show the verification method returned (`etag` or `block0_blake3`) and the row MUST move to `Probing` then `Running` via daemon events

#### Scenario: Conflicting refresh is not hidden
- **WHEN** the daemon returns `409 Conflict` for a refresh
- **THEN** the UI MUST show the daemon's reason, keep the download in `AwaitingRefresh`, and offer an explicit restart-from-zero action

### Requirement: Ctrl+K Command Palette
`Ctrl+K` or `Cmd+K` SHALL open a command palette offering Quick Add URL, FTS5 history search through `/v1/history/search`, pause or resume all, speed-limit presets, and opening settings and rules. It MUST be fully keyboard operable and MUST NOT use blur or backdrop effects.

#### Scenario: History search latency
- **WHEN** the palette searches a `50,000`-row history
- **THEN** the daemon-reported `elapsed_ms` MUST be under `50 ms` at p95 and results MUST appear within `100 ms` at p95 end to end

#### Scenario: Quick add from the palette
- **WHEN** a URL is typed or pasted and `Enter` is pressed
- **THEN** one download MUST be enqueued through the backend and the palette MUST close with focus returned to the prior element

#### Scenario: Hostile query text is inert
- **WHEN** the query contains FTS5 operators, quotes, or control characters
- **THEN** the query MUST be passed to the daemon sanitizer unchanged and the UI MUST NOT fail or execute any client-side interpretation

### Requirement: Silent Toast-Only Mode and Floating Drop Basket
With Silent Mode on, download events SHALL NOT raise, focus, or restore any window and MUST surface only as coalesced OS notifications. The optional always-on-top Drop Basket SHALL accept dropped URLs and text, MUST be created on demand and destroyed when disabled, and MUST forward only validated URL strings to the backend.

#### Scenario: Silent mode never steals focus
- **WHEN** a download completes while Silent Mode is on and another application has focus
- **THEN** that application MUST keep focus and no app window MUST appear, with at most one coalesced notification per `2 s`

#### Scenario: Drop basket rejects non-URLs
- **WHEN** a file or text that contains no valid `http` or `https` URL is dropped on the basket
- **THEN** nothing MUST be enqueued and an inline error MUST be shown

#### Scenario: Basket does not leak memory when disabled
- **WHEN** the basket is disabled
- **THEN** its WebView MUST be destroyed and tray-idle RSS MUST still meet the `40 MB` budget

### Requirement: Active-Window Memory Budget and Accessibility
With the window visible, `50,000` history rows loaded, and four active downloads, combined shell, WebView, and daemon RSS SHALL stay below `180 MB`. The UI MUST meet WCAG 2.2 AA for contrast, focus visibility, target size, and reduced motion, supporting light, dark, and forced-colors themes. The theme SHALL follow the system by default.

#### Scenario: Active RSS budget
- **WHEN** combined RSS is sampled over `60 s` in the active scenario on each Tier-1 OS
- **THEN** the maximum MUST be below `180 MB`, with the measurement and hardware recorded verbatim

#### Scenario: Contrast and focus are enforced
- **WHEN** automated checks evaluate the `24` semantic token pairs in light and dark themes (`48` checks)
- **THEN** text pairs MUST be at least `4.5:1`, focus and boundary graphics at least `3:1`, and every interactive element MUST show a visible focus ring

#### Scenario: Dark themes differ
- **WHEN** a token has a different value in the `[data-theme="dark"]` block and the `prefers-color-scheme: dark` block
- **THEN** the token test fails and names the token

#### Scenario: No forbidden visual effects
- **WHEN** the built CSS is scanned
- **THEN** it MUST contain no `backdrop-filter`, `blur(`, `linear-gradient`, or `radial-gradient`, and no remote font or script URLs

### Requirement: Recent Folders in the Add Dialog
The add dialog SHALL offer the five most recently used download folders, newest first and without duplicates. A folder that no longer exists or is not writable MUST NOT be offered. Choosing one MUST pass the same path checks as a typed folder.

#### Scenario: Recent folder chosen
- **WHEN** the user chooses a recent folder
- **THEN** the download is saved there

#### Scenario: Folder removed
- **WHEN** a recent folder has been deleted or its drive is not connected
- **THEN** it is not in the list

### Requirement: Custom Request Headers and curl Import
The add dialog SHALL let the user enter request headers or paste a `curl` command. Values of `Cookie`, `Authorization` and similar headers MUST be masked. Header values MUST NOT be saved in browser storage or shown again after the download has been added.

#### Scenario: Reserved header
- **WHEN** the user enters `Host`, `Range`, `Content-Length` or another reserved header
- **THEN** the dialog explains the refusal and nothing is added

#### Scenario: Header injection
- **WHEN** a header name or value contains a line break or NUL
- **THEN** it is refused

#### Scenario: Pasted command reviewed
- **WHEN** the user pastes a `curl` command
- **THEN** the dialog fills in the URL, file name and masked headers, and waits for confirmation

### Requirement: Slow-Download Explanation
The details view SHALL show the primary cause from the diagnostics endpoint in plain language with its measurements, and SHALL offer an action only when one applies. An unknown cause MUST be shown as unknown.

#### Scenario: User limit
- **WHEN** the cause is the user's own speed limit
- **THEN** the view shows the limit and a link to the setting

#### Scenario: Unknown cause
- **WHEN** the cause is unknown
- **THEN** the view says that there is not enough evidence, and suggests no action

### Requirement: Metered and Assembly Status
The list and details views SHALL distinguish an automatic metered pause from a manual pause, and SHALL show progress while a stream is being assembled. Both states MUST be available to screen readers.

#### Scenario: Metered pause
- **WHEN** a download is paused because of a metered connection
- **THEN** its status says so and offers "Resume anyway"

#### Scenario: Stream assembly
- **WHEN** all segments are complete and the file is being assembled
- **THEN** the status is "Finalizing" with a percentage

### Requirement: Smart Add Dialog
One input SHALL accept a link, several links, a magnet link, a pasted `curl` command, or an HLS or DASH address, and SHALL offer a button for torrent and Metalink files. Headers, checksum, allowed hosts and paused start SHALL be in a closed section. Checksum and allowed hosts MUST be shown only for `http` and `https` downloads.

#### Scenario: One bad line in a batch
- **WHEN** a batch contains one link that the daemon refuses
- **THEN** the other links are added and the dialog shows the reason next to the refused one

#### Scenario: Unsupported scheme
- **WHEN** the input is `javascript:` or `file:`
- **THEN** nothing is added and the dialog explains why

### Requirement: Seven Searchable Settings Sections
Settings SHALL have exactly seven sections: General & Appearance, Network & Speed, Routing & Automation, Browser & Media, Security & Trust, Saved Remotes, and About Downdeck. Every setting that existed before Phase 8 MUST remain reachable. Expert settings SHALL be in a closed section.

#### Scenario: Search finds a hidden setting
- **WHEN** the user searches for the name of an expert setting
- **THEN** the result opens its section and shows it

### Requirement: Empty State and First Run
An empty list SHALL show one theme-aware illustration and one clear action. A first-run card MAY offer to add a download, connect the browser extension and choose a folder. It MUST be possible to dismiss it for good, and it MUST NOT block the interface.

#### Scenario: Card dismissed
- **WHEN** the user dismisses the card and starts the application again
- **THEN** the card is not shown

### Requirement: Keyboard Shortcut Sheet
`F1` SHALL open a list of all shortcuts, and `Esc` SHALL close it and return the focus.

#### Scenario: Focus returned
- **WHEN** the sheet is closed
- **THEN** the element that had the focus before has it again
