## RENAMED Requirements

- FROM: `### Requirement: Network-Free Browser Stream Sniffer (Zero New Permissions)`
- TO: `### Requirement: Network-Free Browser Stream Sniffer`

## MODIFIED Requirements

### Requirement: Network-Free Browser Stream Sniffer
The browser extension stream sniffer MUST use only `webRequest` and the optional `<all_urls>` grant (`onHeadersReceived` + `onBeforeRequest`), MUST preserve `connect-src 'none'` (`R-6`), and MUST NEVER invoke `fetch()` or `XMLHttpRequest` to download or inspect manifest bodies.

#### Scenario: Stream metadata is captured into a bounded per-tab LRU
- **WHEN** access to sites is granted and a tab receives an HLS (`.m3u8`), DASH (`.mpd`), or standalone progressive `video/*`/`audio/*` response meeting the minimum size threshold (excluding adaptive byte-range chunks such as `?range=`, `vod-adaptive`, and `googlevideo.com/videoplayback`)
- **THEN** the extension records only URL, MIME, `Content-Length`, `tabId`, page title, and `referrer` into `storage.session` capped at `<= 20` streams per tab and `<= 100` global (deduplicating repeated progressive URLs by path), clearing entries on tab close or navigation.

#### Scenario: Manifest fetching and DRM refusal execute exclusively in the daemon
- **WHEN** the user requests inspection of a captured `.m3u8` or `.mpd` stream
- **THEN** the extension calls the closed native-host RPC `inspect_stream`, the daemon fetches up to `2 MiB` via SSRF-safe `dm-net` `SecureHttpTransport`, and if FairPlay (`SAMPLE-AES` + `com.apple.streamingkeydelivery`), Widevine (`edef8ba9-79d6-4ace-a3c8-27dcd51d21ed` / `com.widevine.alpha`), or PlayReady (`9a04f079-9840-4286-ab92-e65be0885f95` / `MSPR`) is detected, the UI displays **`DRM — Unsupported`** with no download button.

## ADDED Requirements

### Requirement: Download Button on Videos
While the user allows access to sites and has the button switched on, the extension SHALL register its script at run time and show an IDM-style `"Download video"` pill on any non-DRM video of at least `200 x 112` pixels under the pointer or keyboard focus. The script MUST change nothing in the page except for its own closed-shadow Top-Layer popover, and MUST only ask the background page, which decides. Direct single-file videos download in one click; HLS/DASH and page-fed (MSE/blob) videos open an in-page quality dropdown showing human-readable resolutions, format, estimated size, and an audio-only option, where one click on any row starts the download in Downdeck.

#### Scenario: Video with its own address
- **WHEN** the user clicks the button on a video whose source is an `http` or `https` file
- **THEN** Downdeck MUST receive that file immediately and the button MUST show a confirmation toast

#### Scenario: Video that the page feeds with a detected HLS/DASH stream
- **WHEN** the source is a `blob:` address and the tab has detected HLS/DASH streams
- **THEN** clicking the button MUST open the in-page quality dropdown populated via `inspect_stream`, and clicking a quality row MUST send that variant and default audio track to Downdeck

#### Scenario: Page-fed MSE video without a manifest (YouTube, Vimeo, etc.)
- **WHEN** the source is a `blob:` address on a valid `http(s)` page and no HLS/DASH manifest was detected in the tab
- **THEN** clicking the button MUST open the in-page quality dropdown populated via `inspect_media` (backed by the daemon's verified `yt-dlp` sidecar), and clicking a quality row MUST call `enqueue_media` with the selected `format_selector`

#### Scenario: Click made by the page
- **WHEN** a script of the page clicks the button or a quality option
- **THEN** nothing MUST be sent

#### Scenario: Protected video, camera or call
- **WHEN** the video uses `mediaKeys`, plays a camera or a call, or its stream/media is DRM-protected
- **THEN** no download MUST be offered

#### Scenario: Forged message
- **WHEN** a page script sends any other message, an address that is not `http` or `https`, a `format_selector` starting with `-` or containing control characters, or a message after the button was switched off
- **THEN** the background page MUST refuse it and send nothing to Downdeck
