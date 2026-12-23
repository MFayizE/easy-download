# extension-download-capture Specification

## Purpose

Specify the MV3 extension's download hand-off: least-privilege permission model, stateless service-worker lifecycle, a pure classifier that requires positive GET evidence, commit-after-confirm with `abort_handoff`, a fail-open guarantee for every failure, and the controls (global/per-site/one-shot bypass, popup, badge) that replace modifier-key bypass.

## Requirements

### Requirement: Least-Privilege MV3 Manifest for Both Browser Families
The extension SHALL ship Manifest V3 for Chromium (`background.service_worker`) and Firefox (`background.scripts`). Required permissions MUST be limited to `downloads`, `nativeMessaging`, `storage`, `contextMenus`, `activeTab`, `scripting`, and `alarms`; `webRequest`, `cookies`, and `<all_urls>` host access MUST be optional only. It MUST declare `incognito: "not_allowed"` and no content scripts.

#### Scenario: Default install is manual mode
- **WHEN** the extension is freshly installed and no optional permission is granted
- **THEN** no `webRequest` listener MUST be registered, no download MUST be auto-intercepted, and context-menu capture MUST work

#### Scenario: Both builds are MV3
- **WHEN** the Firefox build is produced with the project scripts
- **THEN** its manifest MUST have `manifest_version: 3` and MUST retain `optional_host_permissions` (WXT defaults Firefox to MV2 and drops it)

#### Scenario: Browser-specific keys are not leaked
- **WHEN** the Firefox manifest is generated
- **THEN** it MUST NOT contain `minimum_chrome_version`, and Chromium manifests MUST set `minimum_chrome_version: "120"`; Firefox MUST set `strict_min_version: "140.0"` and gecko ID `downdeck@mfayize.github.io`

#### Scenario: Forbidden manifest keys are absent
- **WHEN** either manifest is generated
- **THEN** it MUST NOT contain `content_scripts`, `externally_connectable`, `web_accessible_resources`, or required `host_permissions`

### Requirement: Stateless Service Worker With On-Demand Native Port
All durable state SHALL live in `storage.local` or `storage.session`; global variables MUST NOT be relied on. The native port MUST be opened on demand, closed after `20 s` idle, refreshed for badge data by a `60 s` (configurable `30–300 s`) alarm, reconnected with exponential backoff (`1 s` to `30 s`, jittered, at most `3` attempts per user action), and MUST NOT poll while the popup is closed except on the alarm.

#### Scenario: Idle extension holds no port
- **WHEN** `60 s` pass with no downloads and the popup closed
- **THEN** no native port MUST be open and the Chromium service worker MUST be terminated or terminable

#### Scenario: Unregistered host does not cause a retry storm
- **WHEN** `connectNative` fails with "host not found"
- **THEN** the extension MUST stop after `3` attempts, show badge `!`, and issue no further attempts until the next alarm, popup open, or user action

#### Scenario: Worker restart loses nothing critical
- **WHEN** the worker is killed mid-handoff
- **THEN** no half-committed state MUST be persisted and the browser download MUST remain untouched

### Requirement: Pure Classification With Positive-GET Evidence
The extension SHALL intercept a download only when a pure classifier approves it: item still `in_progress`, not incognito, not started by an extension, `http`/`https` scheme, size/type gate met, host and extension not excluded, switches and bypass clear, fewer than `4` hand-offs in flight, and a method cache proving every hop was `GET`. The effective URL SHALL be `(item.finalUrl && item.finalUrl.length > 0) ? item.finalUrl : item.url`.

#### Scenario: Chrome empty finalUrl falls back to url
- **WHEN** `item.finalUrl` is `""` or absent (Firefox has no `finalUrl`)
- **THEN** classification and cache lookup MUST use `item.url` and MUST NOT use an empty string

#### Scenario: Unknown evidence means no interception
- **WHEN** the method cache has no entry for the effective URL (expired, evicted, worker restarted)
- **THEN** the download MUST be left to the browser

#### Scenario: Unsupported schemes are never touched
- **WHEN** the URL scheme is `blob:`, `data:`, `file:`, `filesystem:`, `chrome:`, `chrome-extension:`, `moz-extension:`, `about:`, `ftp:`, or `javascript:`
- **THEN** classification MUST return "do not intercept"

#### Scenario: Size gate
- **WHEN** `totalBytes` is known and below the threshold, or unknown and neither extension nor MIME is include-listed
- **THEN** the download MUST NOT be intercepted

#### Scenario: Every precondition is required
- **WHEN** any single precondition fails (item not `in_progress`, `incognito`, `byExtensionId` set, switch off, bypass armed, `4` hand-offs in flight, excluded host or extension)
- **THEN** classification MUST return "do not intercept"

### Requirement: POST and One-Time-URL Protection
A non-blocking `webRequest.onBeforeRequest` listener (registered only when `webRequest` and host access are granted) SHALL record `{url, method, tabId, requestId, ts}` in `storage.session` with a `120 s` TTL and a `256`-entry LRU cap, linking redirect chains so that any non-`GET` hop taints the whole chain. The cache MUST NOT store headers or request bodies.

#### Scenario: POST export is never cancelled
- **WHEN** a top-level form `POST` returns `Content-Disposition: attachment`
- **THEN** the download MUST complete in the browser untouched and the daemon MUST receive no job

#### Scenario: Post-Redirect-Get is treated as unsafe
- **WHEN** a `POST` responds `303` to a `GET` that serves the file
- **THEN** the chain MUST be tainted and the download MUST NOT be intercepted

#### Scenario: Single-use URL survives
- **WHEN** a server serves a token URL once and the daemon's request would fail
- **THEN** the browser's own download MUST complete with correct bytes

### Requirement: Commit-After-Confirm With Abort
For an eligible download the extension SHALL send `enqueue` (deadline `1.5 s`) and poll `confirm` (every `250 ms`, up to `5 s`); it MAY cancel and erase the browser item only after `confirm { commit: true }` reports the job running with bytes received. After any other outcome following job creation it MUST send `abort_handoff` before leaving or resuming the browser copy. `Queued`, `queue_full`, `Failed`, `Cancelled`, and `AwaitingRefresh` MUST fail open immediately.

#### Scenario: Successful commit
- **WHEN** the daemon reports the job running with `downloaded_bytes > 0`
- **THEN** the extension MUST commit, cancel and erase the browser item, and show badge `✓`

#### Scenario: Failure after enqueue leaves no duplicate
- **WHEN** the daemon job fails or times out after `enqueue` succeeded
- **THEN** the extension MUST send `abort_handoff`, resume the browser item if it paused it, and the daemon MUST hold no orphaned job

#### Scenario: Full queue is immediate
- **WHEN** the host answers `queue_full` or the job returns `Queued` for an intercepted download
- **THEN** the extension MUST fail open without waiting `5 s` and without leaving a daemon job

#### Scenario: Pause is optional and reversible
- **WHEN** the item reports `canResume: true` and the extension paused it for the probe
- **THEN** any fail-open path MUST resume it, and if resume fails the item MUST remain visible as a retryable browser download

### Requirement: Exhaustive Fail-Open Guarantee
Whenever the host is unregistered, unreachable, version-mismatched, crashes, or the daemon is offline, rejects the URL, is SSRF-blocked, cannot authenticate to the server, or any hand-off step times out, the browser's own download SHALL continue unmodified, the failure SHALL be shown on the badge/popup (without URLs or secrets), and no browser download MUST be cancelled before the commit point.

#### Scenario: Daemon killed mid-handoff
- **WHEN** the daemon process is killed after `enqueue` but before commit
- **THEN** the browser file MUST complete with SHA-256 equal to the source

#### Scenario: Host missing
- **WHEN** the native host is not registered
- **THEN** every download MUST proceed in the browser and the popup MUST explain how to run `downdeck native-host install`

#### Scenario: Protocol skew disables capture
- **WHEN** `hello` reports an unsupported `native_protocol_version`
- **THEN** auto-capture MUST be disabled with an update banner and browser downloads MUST be untouched

### Requirement: Bypass Controls and Popup
The extension SHALL provide a global capture switch, a per-site (exact host) bypass, a `10 s` one-shot "Bypass next download" armed from the popup or a `commands` shortcut, and a popup showing connection state, global speed and counts, Pause/Resume all, the `AwaitingRefresh` count, and the five most recent hand-offs, in the `docs/design/MASTER.md` token style (WCAG 2.2 AA, no gradients, blur, remote assets, or telemetry).

#### Scenario: One-shot bypass expires
- **WHEN** "Bypass next download" is armed and `10 s` elapse with no download
- **THEN** interception MUST resume automatically

#### Scenario: Popup is operable by keyboard
- **WHEN** only the keyboard is used
- **THEN** every control MUST be reachable with a visible focus ring, switches MUST expose `role="switch"`, and state changes MUST be announced via one polite live region

#### Scenario: Another download manager acted first
- **WHEN** the item is no longer `in_progress` when re-checked
- **THEN** the extension MUST NOT enqueue it
