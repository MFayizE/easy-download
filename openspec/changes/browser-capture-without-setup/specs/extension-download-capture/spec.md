## REMOVED Requirements

### Requirement: Least-Privilege MV3 Manifest for Both Browser Families
**Reason**: It made capture a manual mode after installation, so nothing happened until the user found a permission.
**Migration**: See "MV3 Manifest and Permissions".

### Requirement: Pure Classification With Positive-GET Evidence
**Reason**: Without access to a site there is never evidence, so no download was taken over.
**Migration**: See "Pure Classification With Request Evidence".

### Requirement: Commit-After-Confirm With Abort
**Reason**: Its pause depended on a browser value that is never true for a new download, so both programs loaded the file.
**Migration**: See "One Copy and Commit-After-Confirm".

## MODIFIED Requirements

### Requirement: POST and One-Time-URL Protection
A non-blocking `webRequest.onBeforeRequest` listener (it receives requests only of sites the user has allowed) SHALL record `{url, method, tabId, requestId, ts}` in `storage.session` with a `120 s` TTL and a `256`-entry LRU cap, linking redirect chains so that any non-`GET` hop taints the whole chain. The cache MUST NOT store headers or request bodies.

#### Scenario: POST export is never cancelled
- **WHEN** a top-level form `POST` returns `Content-Disposition: attachment`
- **THEN** the download MUST complete in the browser with correct bytes, and the daemon MUST keep no job; with access to the site it MUST receive none at all

#### Scenario: Post-Redirect-Get is treated as unsafe
- **WHEN** a `POST` responds `303` to a `GET` that serves the file
- **THEN** the chain MUST be tainted and the download MUST NOT be intercepted

#### Scenario: Single-use URL survives
- **WHEN** a server serves a token URL once and the daemon's request would fail
- **THEN** the browser's own download MUST complete with correct bytes

## ADDED Requirements

### Requirement: MV3 Manifest and Permissions
The extension SHALL ship Manifest V3 for Chromium (`background.service_worker`) and Firefox (`background.scripts`). Required permissions MUST be limited to `downloads`, `nativeMessaging`, `storage`, `contextMenus`, `activeTab`, `scripting`, `alarms`, and `webRequest`; `cookies` and `<all_urls>` host access MUST be optional only. `webRequest` alone shows no install warning and sees no request until the user allows access to sites. It MUST declare `incognito: "not_allowed"` and no content scripts.

#### Scenario: Capture works directly after installation
- **WHEN** the extension is freshly installed, no optional permission is granted, and a file of known size is downloaded
- **THEN** Downdeck MUST take it over, no permission question MUST appear, and context-menu capture MUST work

#### Scenario: Capture switched off
- **WHEN** the user switches automatic capture off
- **THEN** no download MUST be intercepted and the daemon MUST NOT be started

#### Scenario: Both builds are MV3
- **WHEN** the Firefox build is produced with the project scripts
- **THEN** its manifest MUST have `manifest_version: 3` and MUST retain `optional_host_permissions` (WXT defaults Firefox to MV2 and drops it)

#### Scenario: Browser-specific keys are not leaked
- **WHEN** the Firefox manifest is generated
- **THEN** it MUST NOT contain `minimum_chrome_version`, and Chromium manifests MUST set `minimum_chrome_version: "120"`; Firefox MUST set `strict_min_version: "140.0"` and gecko ID `downdeck@mfayize.github.io`

#### Scenario: Forbidden manifest keys are absent
- **WHEN** either manifest is generated
- **THEN** it MUST NOT contain `content_scripts`, `externally_connectable`, `web_accessible_resources`, or required `host_permissions`

### Requirement: Pure Classification With Request Evidence
The extension SHALL intercept a download only when a pure classifier approves it: item still `in_progress`, not incognito, not started by an extension, `http`/`https` scheme, size/type gate met, host and extension not excluded, switches and bypass clear, fewer than `4` hand-offs in flight, and no hop that is known to be anything but `GET`. The effective URL SHALL be `(item.finalUrl && item.finalUrl.length > 0) ? item.finalUrl : item.url`.

#### Scenario: Chrome empty finalUrl falls back to url
- **WHEN** `item.finalUrl` is `""` or absent (Firefox has no `finalUrl`)
- **THEN** classification and cache lookup MUST use `item.url` and MUST NOT use an empty string

#### Scenario: Unknown evidence needs the same file
- **WHEN** the method cache has no entry for the effective URL (no access to the site, expired, evicted, worker restarted) and `confirm` does not answer `matches: "yes"`
- **THEN** the hand-off MUST be taken back and the browser MUST finish the download

#### Scenario: Unknown evidence and unknown size
- **WHEN** nothing is known about the request and the browser reports no size
- **THEN** the download MUST be left to the browser and the daemon MUST receive no job

#### Scenario: Unsupported schemes are never touched
- **WHEN** the URL scheme is `blob:`, `data:`, `file:`, `filesystem:`, `chrome:`, `chrome-extension:`, `moz-extension:`, `about:`, `ftp:`, or `javascript:`
- **THEN** classification MUST return "do not intercept"

#### Scenario: Size gate
- **WHEN** `totalBytes` is known and below the threshold, or unknown and neither extension nor MIME is include-listed
- **THEN** the download MUST NOT be intercepted

#### Scenario: Every precondition is required
- **WHEN** any single precondition fails (item not `in_progress`, `incognito`, `byExtensionId` set, switch off, bypass armed, `4` hand-offs in flight, excluded host or extension)
- **THEN** classification MUST return "do not intercept"

### Requirement: One Copy and Commit-After-Confirm
For an eligible download the extension SHALL hold the browser copy, send `enqueue` (deadline `3 s`) and poll `confirm` (every `250 ms`, up to `5 s`); it MAY cancel and erase the browser item only after `confirm { commit: true }` reports the job running with bytes received and no different file. After any other outcome it MUST send `abort_handoff` before it lets the browser go on. `Queued`, `queue_full`, `Failed`, `Cancelled`, and `AwaitingRefresh` MUST fail open immediately.

#### Scenario: Successful commit
- **WHEN** the daemon reports the job running with `downloaded_bytes > 0`
- **THEN** the extension MUST commit, cancel and erase the browser item, and show badge `✓`

#### Scenario: Failure after enqueue leaves no duplicate
- **WHEN** the daemon job fails or times out after `enqueue` succeeded
- **THEN** the extension MUST send `abort_handoff`, resume the browser item if it paused it, and the daemon MUST hold no orphaned job

#### Scenario: Full queue is immediate
- **WHEN** the host answers `queue_full` or the job returns `Queued` for an intercepted download
- **THEN** the extension MUST fail open without waiting `5 s` and without leaving a daemon job

#### Scenario: Only one program loads the file
- **WHEN** a hand-off begins in Chrome or Edge
- **THEN** the browser copy MUST be held before the file name is settled and paused until the hand-off is decided, so that a download Downdeck takes over never appears in the browser

#### Scenario: Pause is reversible
- **WHEN** the extension paused the browser copy and the hand-off fails, or the worker ends in between
- **THEN** the browser copy MUST be resumed, by the next worker if necessary

#### Scenario: Firefox would ask the server again
- **WHEN** the browser is Firefox and the item does not report `canResume: true`
- **THEN** the extension MUST NOT pause it, because resuming would lose a one-time link

#### Scenario: Different file
- **WHEN** `confirm` answers `matches: "no"`
- **THEN** the extension MUST send `abort_handoff` and the browser MUST finish the download

#### Scenario: Answer to enqueue comes too late
- **WHEN** the host accepts the job after the deadline and the browser copy goes on
- **THEN** the extension MUST send `abort_handoff` for that job at once

#### Scenario: Answer to the commit is lost
- **WHEN** `confirm { commit: true }` gets no answer
- **THEN** the extension MUST send `abort_handoff`, MUST treat `not_abortable` as a completed commit, and MUST resume the browser copy after any other answer

### Requirement: Daemon Start for Capture
While automatic capture is on, the extension SHALL send `start_daemon` after installation, at browser start, and when a captured download finds the daemon offline; it then sends the download one more time. It MUST do so at most once in `60 s`.

#### Scenario: First download after a restart of the computer
- **WHEN** nothing of Downdeck runs and the user downloads a file
- **THEN** the daemon MUST be started and take over this very download

#### Scenario: Daemon cannot start
- **WHEN** the start fails, or the user stopped the daemon less than `60 s` after an automatic start
- **THEN** the browser MUST finish the download and no further start MUST be tried within `60 s`

### Requirement: Welcome Page
After installation, and only then, the extension SHALL open a page that tells whether Downdeck is connected, that downloads now go to Downdeck, how to switch this off, and that offers the button on videos with the reason for the permission it needs.

#### Scenario: Extension is updated
- **WHEN** the browser installs a new version or restarts
- **THEN** the page MUST NOT open

#### Scenario: Permission is refused
- **WHEN** the user refuses the access to sites
- **THEN** the page MUST say that videos get no button, and capture MUST go on working
