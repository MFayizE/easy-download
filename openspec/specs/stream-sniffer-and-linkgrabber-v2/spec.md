# stream-sniffer-and-linkgrabber-v2 Specification

## Purpose

Defines the zero-new-permission, network-free browser stream sniffer (`downdeck_streams_v1` LRU cache, daemon-side `inspect_stream`, fail-closed `DRM — Unsupported` enforcement) and LinkGrabber v2 collapsible Nested Packages and user-driven gallery pagination helper.

## Requirements

### Requirement: Network-Free Browser Stream Sniffer (Zero New Permissions)
The browser extension stream sniffer MUST reuse only the existing optional `webRequest` + `<all_urls>` grant (`onHeadersReceived` + `onBeforeRequest`), MUST preserve `connect-src 'none'` (`R-6`), and MUST NEVER invoke `fetch()` or `XMLHttpRequest` to download or inspect manifest bodies.

#### Scenario: Stream metadata is captured into a bounded per-tab LRU
- **WHEN** optional `webRequest` is granted and a tab receives an HLS (`.m3u8`), DASH (`.mpd`), or progressive `video/*`/`audio/*` response meeting the minimum size threshold
- **THEN** the extension records only URL, MIME, `Content-Length`, `tabId`, page title, and `referrer` into `storage.session` capped at `<= 20` streams per tab and `<= 100` global, clearing entries on tab close or navigation.

#### Scenario: Manifest fetching and DRM refusal execute exclusively in the daemon
- **WHEN** the user requests inspection of a captured `.m3u8` or `.mpd` stream
- **THEN** the extension calls the closed native-host RPC `inspect_stream`, the daemon fetches up to `2 MiB` via SSRF-safe `dm-net` `SecureHttpTransport`, and if FairPlay (`SAMPLE-AES` + `com.apple.streamingkeydelivery`), Widevine (`edef8ba9-79d6-4ace-a3c8-27dcd51d21ed` / `com.widevine.alpha`), or PlayReady (`9a04f079-9840-4286-ab92-e65be0885f95` / `MSPR`) is detected, the UI displays **`DRM — Unsupported`** with no download button.

### Requirement: Visual LinkGrabber v2 Nested Packages and Pagination Helper
LinkGrabber v2 MUST add collapsible Nested Packages (grouping captured links by domain, preset/MIME, or custom regex capture group) and a strictly user-driven gallery pagination helper with zero background scraping.

#### Scenario: Captured links group into collapsible packages
- **WHEN** LinkGrabber loads links from multiple domains and file types
- **THEN** users can toggle Nested Package grouping by domain, preset/MIME, or custom regex group and select/deselect an entire package in one click.

#### Scenario: Gallery pagination helper never scrapes automatically
- **WHEN** a capture contains pagination links such as `?page=2` or `/page/2`
- **THEN** LinkGrabber surfaces them as an explicit suggestion list without performing any background network request.

### Requirement: Opt-In Rust-Side Desktop Clipboard Monitor
The Desktop Clipboard Monitor MUST default strictly **OFF**, read the OS clipboard exclusively inside Rust via `arboard 3.7.0` (`default-features = false, features = ["wayland-data-control"]`) with zero `tauri-plugin-clipboard-manager` WebView exposure, and NEVER silently start a download.

#### Scenario: Disabled by default and isolated from WebView XSS
- **WHEN** `downdeck-desktop` starts with default settings
- **THEN** clipboard monitoring is inactive and no clipboard-read Tauri command or plugin capability is exposed to JavaScript.

#### Scenario: Enabled monitor debounces URLs and prompts via toast
- **WHEN** a user explicitly enables Clipboard Monitor in Settings or the tray and copies a valid `http`/`https` URL
- **THEN** Rust debounces changes (`500 ms`), deduplicates repeats, validates `http`/`https` syntax, and emits a compact toast offering one-click enqueue without auto-starting a transfer.

### Requirement: Stream Count on the Toolbar Badge
When the optional stream detection permission is granted, the extension SHALL show the number of streams detected on the active tab on its toolbar badge. The badge MUST show the first that applies of: the `!` error mark, the `✓` capture mark, the stream count, `OFF`, the number of downloads that wait for a new address, nothing.

#### Scenario: Count follows the tab
- **WHEN** the user switches between a tab with three detected streams and a tab with none
- **THEN** the badge shows `3` and then nothing

#### Scenario: Error mark preserved
- **WHEN** the extension shows the `!` mark and a stream is detected
- **THEN** the `!` mark remains visible until it is cleared

#### Scenario: Capture switched off
- **WHEN** capture is switched off and the active tab has two detected streams
- **THEN** the badge shows `2`, and `OFF` on tabs without streams

#### Scenario: Permission not granted
- **WHEN** the optional permission has not been granted
- **THEN** no count is shown, also not for streams detected before the permission was withdrawn, and the extension does not ask for the permission without a user action

### Requirement: Stream Picker Shortcut
The extension SHALL provide a command with the suggested shortcut `Alt+Shift+V` that opens the stream picker for the active tab. It MUST add no manifest permission and no content script.

#### Scenario: Shortcut used
- **WHEN** the user presses the shortcut on a tab with detected streams
- **THEN** the picker opens with those streams

#### Scenario: Popup cannot be opened by the shortcut
- **WHEN** the browser does not let the extension open its popup
- **THEN** the same picker opens in a small extension window for that tab

#### Scenario: Shortcut already taken
- **WHEN** the browser does not assign the suggested shortcut
- **THEN** the picker remains reachable from the popup

#### Scenario: Permission gate unchanged
- **WHEN** the manifest checks `R-1` to `R-14` run
- **THEN** the required and optional permissions are the same as before

### Requirement: Paired Video and Audio Picker
The picker SHALL show the qualities and audio tracks returned by the daemon and SHALL enqueue one selected video quality together with one audio track. The extension MUST NOT request the playlist itself. A stream refused for DRM MUST have no download button.

#### Scenario: Separate audio
- **WHEN** a stream has separate audio tracks
- **THEN** the default choice includes an audio track, and one file with both tracks is saved

#### Scenario: Hostile names
- **WHEN** a page title or track name contains markup or control characters
- **THEN** it is shown as plain text

#### Scenario: DRM stream
- **WHEN** the daemon reports unsupported DRM
- **THEN** the picker shows the reason and offers no download

### Requirement: Popup Controls and Setup Guidance
The popup SHALL show the connection state, capture controls with accessible switches, and recent items. If the native host is missing, it SHALL tell the user to open Downdeck to finish the setup. It MUST NOT show raw error codes or timing values.

#### Scenario: Native host missing
- **WHEN** the browser cannot start the native host
- **THEN** the popup shows the setup guidance and no control reports success

#### Scenario: Switch used with a screen reader
- **WHEN** a switch has the focus
- **THEN** its role, name and state are exposed, and the space key changes it
