# Proposal: Everyday Use

> **Status:** DRAFT for the Architect. The owner asked for an audit of the whole application and approved these fixes on 2026-12-24. Committed to `main` on 2026-12-25 before the review of the Architect. Baseline: commit `d0d29cf` with the open changes `browser-capture-without-setup` and `reliable-downloads`.

## Why

The audit found points that annoy a user every day, although nothing is broken:

1. Files went to a hidden folder inside the application data, not to "Downloads".
2. Nothing said that a download was finished, except in silent mode.
3. A double click on a finished file showed technical details and did not open the file.
4. The list said "Failed" and not why. The reason in the details used words such as "SSRF policy blocked target address".
5. A file that the user had moved still counted as "Completed", and opening it failed.
6. The minimize button closed the window into the tray, so that the application seemed to be gone.
7. A resumed download that had to wait for its turn still said "Paused".
8. In a narrow window the state of a download was outside of the window.

## What Changes

- **New files go to the "Downloads" folder of the user.** Portable copies, an explicit `--dest-dir` and a folder chosen in the settings stay as they are.
- **Notifications** when a download finishes, fails or needs a new link, while the main window is closed, minimized or behind another program.
- **A double click or `Enter` opens a complete file.** For other downloads it shows the details, which are also in the menu of the row.
- **Reasons in plain words**, in the row, in the message and in the notification.
- **"File missing"** as the state of a complete download whose file is gone.
- **Minimize is minimize.** Only closing the window goes to the tray, and the first time a notification says so.
- **"Queued"** at once for a resumed download that has to wait.
- **Columns leave a narrow window in a fixed order.** Name, progress and state stay.
- **Links can be dropped on the main window.**
- **Clearer names of actions:** "New link", "Locate file", "Send to another computer", "Remove from list".

One optional field is added: `error_message` in `DownloadSummary`. No route, error code, crate or npm dependency is added. `POLICY_ROWS` stays at 72. The `windows-sys` features `Win32_UI_Shell` and `Win32_UI_WindowsAndMessaging` are enabled, and `Cargo.lock` does not change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `daemon-ipc-and-cli`: default folder, reasons, missing files and waiting downloads.
- `high-density-download-ui`: opening files, reasons, narrow windows and dropped links.
- `tauri-desktop-shell`: minimize, closing to the tray and notifications.

## Impact

- **For the Architect:** two decisions change. The default folder is no longer inside the data folder, and a minimized window keeps its web view in memory. The budget of 40 MB still applies to the closed window.
- **Existing installations:** the setting moves to "Downloads" only if it still names the old default folder. Files and unfinished downloads stay where they are.
- **ADRs affected but unchanged:** ADR-004 (IPC), ADR-005 (portable mode).
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged.

## Non-Goals

- One unit system for sizes and speeds. `docs/design/MASTER.md` sets the present one, so the Architect decides.
- A click on a notification does not open the file yet.
- Downloads from the home network, and a new limit for the queue.
