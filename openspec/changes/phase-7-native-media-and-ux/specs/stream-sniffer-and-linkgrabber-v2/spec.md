# stream-sniffer-and-linkgrabber-v2 Delta Specification

## ADDED Requirements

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
