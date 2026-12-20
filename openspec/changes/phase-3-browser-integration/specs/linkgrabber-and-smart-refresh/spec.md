# Spec Delta: LinkGrabber & Smart Refresh

## Purpose
Specify zero-persistent-injection page link capture, context menus, the LinkGrabber v1 extension page (filters, dedup, bounded sequence generation, batch send), and the 1-Click Smart Expired-Link Refresh flow that attaches a fresh link to a daemon download in `AwaitingRefresh` while preserving the daemon's cryptographic identity verification.

## ADDED Requirements

### Requirement: Zero Persistent Content Scripts
The extension SHALL inject code into a page only through `scripting.executeScript` on a user gesture (context-menu item, toolbar action, or command) under `activeTab`, using a bundled static function in the isolated world that returns data by value, modifies nothing, leaves no listener, and never posts to the page. The manifest MUST declare no `content_scripts`.

#### Scenario: Idle pages are untouched
- **WHEN** the user browses without invoking the extension
- **THEN** no extension script MUST run in any page

#### Scenario: Context-menu click grants activeTab
- **WHEN** the user selects "Capture all links on this page…"
- **THEN** `executeScript` MUST succeed on that tab without any host permission granted, on both Chromium and Firefox

#### Scenario: Collection is capped and inert
- **WHEN** a page contains `20,000` anchors
- **THEN** at most `5,000` links MUST be returned, each URL `<= 8 KiB` and each text `<= 256` characters, and the page DOM MUST be unchanged

### Requirement: Context Menu Entries
The extension SHALL create menu entries on install for: link download, link download including login cookies for the link's host, capture all links on page, capture selected links, and refresh expired download, each acting only on explicit selection.

#### Scenario: Cookie variant implies single-use consent
- **WHEN** the user selects the "including my login cookies" entry
- **THEN** cookies MUST be read for that link's exact URL for that one action only and nothing MUST be remembered

### Requirement: LinkGrabber v1 Filtering and Safety
`linkgrabber.html` SHALL provide presets (all, archives, programs, documents, media, images), extension include/exclude lists, text search, a case-insensitive regex filter (pattern `<= 256` chars, evaluated in `<= 200`-item slices with a `12 ms` slice budget and `1.5 s` total cap), deduplication on normalized URL, and a numeric sequence generator limited to `5,000` expansions with scheme and host fixed to the template's. All captured text MUST be rendered as text only.

#### Scenario: Catastrophic regex cannot freeze the UI
- **WHEN** a pathological pattern is applied to `5,000` links
- **THEN** evaluation MUST abort at the cap with a visible message and the UI MUST remain responsive

#### Scenario: Sequence expansion is bounded
- **WHEN** the pattern `file_[001-9999].zip` is entered
- **THEN** expansion MUST be refused with an explanation because it exceeds `5,000`

#### Scenario: Cross-host expansion is impossible
- **WHEN** a template tries to vary the host or scheme
- **THEN** the generator MUST refuse it

#### Scenario: Hostile link text is inert
- **WHEN** a link's text or URL contains HTML or script
- **THEN** it MUST appear as literal text and MUST NOT execute

### Requirement: Batch Send With Per-Action Options
The page SHALL send selected items to the host in chunks of at most `200` per `enqueue` frame with progress and a per-item accepted/rejected summary, and MUST offer only "Include login cookies for these hosts" and "Start paused" as options; destination, routing, proxy, and concurrency MUST remain daemon-side. Payloads MUST be handed to the page through a one-time `storage.session` key, never through URL query or hash.

#### Scenario: Chunked delivery
- **WHEN** `1,000` items are sent
- **THEN** at least `5` frames MUST be used, each `<= 200` items and well under the frame cap

#### Scenario: start_paused is honored for batches
- **WHEN** "Start paused" is ticked
- **THEN** the created jobs MUST be `Paused` and none MUST be classified as an intercept hand-off

#### Scenario: No destination control
- **WHEN** the page is inspected
- **THEN** it MUST contain no directory picker or path field

### Requirement: Smart Refresh Discovery
The popup and badge SHALL list downloads in `AwaitingRefresh` obtained from the host (`GET /v1/downloads?state=AwaitingRefresh`) and the `SmartRefreshRequired` event, showing filename, host, and age only.

#### Scenario: Event raises the badge
- **WHEN** the daemon emits `SmartRefreshRequired`
- **THEN** the badge MUST show the pending count within one alarm tick or immediately if a port is open

### Requirement: 1-Click Refresh With Validated Navigation
Pressing Refresh SHALL arm `{id, filename, expiresAt: now + 5 min}` in `storage.session` and open the stored `referrer` in a new tab only if it parses as an `http://` or `https://` URL of at most `8 KiB`; otherwise no tab MUST open and an error MUST be shown. The next qualifying download, or an explicit user pick among the five most recent browser downloads, MUST be sent as `refresh` instead of `enqueue` using commit-after-confirm.

#### Scenario: Non-http referrer is refused
- **WHEN** the stored referrer is `javascript:…`, `file:…`, `data:…`, or `chrome:…`
- **THEN** `tabs.create` MUST NOT be called

#### Scenario: Armed state expires
- **WHEN** `5 min` pass without a qualifying download
- **THEN** the armed state MUST clear and downloads MUST resume normal hand-off

#### Scenario: Wrong file is rejected without damage
- **WHEN** the new link's content does not match the original (different length, ETag, or Block-0)
- **THEN** the daemon MUST return `409 RefreshIdentityMismatch`, the partial file MUST be untouched, and the browser copy MUST continue

#### Scenario: Verified refresh completes the download
- **WHEN** the new link matches
- **THEN** the daemon MUST resume from the saved offset, `verified_by` MUST be `etag` or `block0_blake3`, and the final file's SHA-256 MUST equal the source

### Requirement: Refresh Credentials and Restarted Daemon
The refresh dialog SHALL always offer the per-action "Include login cookies" choice because daemon-held headers are in-memory only, and without new headers the daemon's previous in-memory headers MUST be reused while they exist.

#### Scenario: Daemon restarted since expiry
- **WHEN** the daemon has restarted and the user refreshes without cookies
- **THEN** the request MUST carry no headers and an authentication failure MUST surface as a clear "needs login cookies" message with the browser copy preserved
