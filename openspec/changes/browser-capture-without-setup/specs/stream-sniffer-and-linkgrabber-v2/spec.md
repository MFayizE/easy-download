## RENAMED Requirements

- FROM: `### Requirement: Network-Free Browser Stream Sniffer (Zero New Permissions)`
- TO: `### Requirement: Network-Free Browser Stream Sniffer`

## MODIFIED Requirements

### Requirement: Network-Free Browser Stream Sniffer
The browser extension stream sniffer MUST use only `webRequest` and the optional `<all_urls>` grant (`onHeadersReceived` + `onBeforeRequest`), MUST preserve `connect-src 'none'` (`R-6`), and MUST NEVER invoke `fetch()` or `XMLHttpRequest` to download or inspect manifest bodies.

#### Scenario: Stream metadata is captured into a bounded per-tab LRU
- **WHEN** access to sites is granted and a tab receives an HLS (`.m3u8`), DASH (`.mpd`), or progressive `video/*`/`audio/*` response meeting the minimum size threshold
- **THEN** the extension records only URL, MIME, `Content-Length`, `tabId`, page title, and `referrer` into `storage.session` capped at `<= 20` streams per tab and `<= 100` global, clearing entries on tab close or navigation.

#### Scenario: Manifest fetching and DRM refusal execute exclusively in the daemon
- **WHEN** the user requests inspection of a captured `.m3u8` or `.mpd` stream
- **THEN** the extension calls the closed native-host RPC `inspect_stream`, the daemon fetches up to `2 MiB` via SSRF-safe `dm-net` `SecureHttpTransport`, and if FairPlay (`SAMPLE-AES` + `com.apple.streamingkeydelivery`), Widevine (`edef8ba9-79d6-4ace-a3c8-27dcd51d21ed` / `com.widevine.alpha`), or PlayReady (`9a04f079-9840-4286-ab92-e65be0885f95` / `MSPR`) is detected, the UI displays **`DRM — Unsupported`** with no download button.

## ADDED Requirements

### Requirement: Download Button on Videos
While the user allows access to sites and has the button switched on, the extension SHALL register its script at run time and show "Download with Downdeck" on a video of at least `200 x 112` pixels under the pointer or the keyboard focus. The script MUST change nothing in the page except for its own element, and MUST only ask the background page, which decides. One click loads a file only if the video itself names its address; otherwise it opens the stream picker.

#### Scenario: Video with its own address
- **WHEN** the user clicks the button on a video whose source is an `http` or `https` file
- **THEN** Downdeck MUST receive that file and the button MUST say so

#### Scenario: Video that the page feeds
- **WHEN** the source is a `blob:` address and the tab has detected streams
- **THEN** the stream picker MUST open and nothing MUST be sent without a choice

#### Scenario: Click made by the page
- **WHEN** a script of the page clicks the button
- **THEN** nothing MUST be sent

#### Scenario: Protected video, camera or call
- **WHEN** the video uses `mediaKeys`, plays a camera or a call, or its stream is DRM-protected
- **THEN** no button MUST appear

#### Scenario: YouTube
- **WHEN** a page or frame belongs to `youtube.com`, `youtube-nocookie.com`, `youtu.be` or `googlevideo.com`
- **THEN** the script MUST NOT run there, and a video from there MUST get no button on other sites

#### Scenario: Forged message
- **WHEN** a page script sends any other message, an address that is not `http` or `https`, or a message after the button was switched off
- **THEN** the background page MUST refuse it and send nothing to Downdeck
