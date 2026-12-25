# Proposal: Browser Capture Without Setup

> **Status:** DRAFT for the Architect. The owner asked for this work on 2026-12-24 and allowed the changes to the extension rules that it needs. Committed to `main` on 2026-12-25 before the review of the Architect. Baseline: commit `d0d29cf`, no public release tag.

## Why

The owner installed Downdeck and the extension in Edge and downloaded a file. Four things went wrong:

1. A file was downloaded twice, once by the browser and once by Downdeck.
2. Nothing asked for a name or a folder.
3. Capture needed a permission that only a hidden control asks for, and in Edge also a restart of the browser. Until then it did nothing and said nothing.
4. A page with a video offered no button.

Tests did not show this, because they granted every permission in advance and never let the browser and the daemon load the same slow file.

## What Changes

- **One copy.** The browser copy is really paused, the daemon reports received bytes at once, and the connector refuses to take over a file that differs from the one the browser reported.
- **Save window.** The desktop application asks for name and folder in a small window while the transfer already runs. The daemon moves the file at the end. "Do not ask again" and Silent Mode switch it off.
- **Capture without setup.** Capture works directly after the extension is installed. A daemon that is not running is started, and the application appears in the tray.
- **Video button.** A page with a video shows a small button, after one permission that a welcome page explains.
- **Connector follows the application.** An update of Downdeck also replaces the copy that browsers use.
- **Clean end.** The connector process ends with the browser.

No route is added: `POLICY_ROWS` stays at 72. No crate and no npm runtime dependency is added.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `extension-download-capture`: capture is on after installation; pause, comparison and commit.
- `linkgrabber-and-smart-refresh`: the video button is the one script that runs without a click. It can be switched off.
- `stream-sniffer-and-linkgrabber-v2`: what the sniffer needs, and the welcome page.
- `extension-release-and-security-gates`: rule R-2.
- `high-density-download-ui`: Silent Mode covers the save window, and a switch for it.
- `tauri-desktop-shell`: the save window, its capability file and `--background`.
- `native-messaging-host`: comparison with the reported file, end with the browser, start of the application.
- `daemon-ipc-and-cli`: `move_file` for `relink`, and received bytes of a running download.

## Impact

- **ADRs amended by this change, which the Architect has to accept:**
  - ADR-013 (safe interception): capture no longer depends on an opt-in permission.
  - ADR-015 (zero persistent injection): one script, the video button, may run without a click. Since 2026-12-25 the access to all sites that it needs is part of the installation (decision of the owner).
  - ADR-010 (native host): the extension may ask for `start_daemon` without a click when capture is on, and the host starts the desktop application.
- **ADRs affected but unchanged:** ADR-004 (IPC), ADR-005 (desktop shell), ADR-012 (registration), ADR-014 (credentials).
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): tray-idle memory `< 40 MB` stays, because the save window is destroyed after use. The interactive answer time of the save window is not part of the transfer: no byte waits for it.
- **Users:** an installed extension that gets a new fixed permission is switched off by the browser until the user agrees. Nothing is published, so this affects only test installations.

## Non-Goals

- Downloads from sites whose terms forbid them, YouTube among them. The video button does not appear there.
- Protected streams (DRM).
- Changing the browser's own download settings.
- Store listings and production extension IDs.
