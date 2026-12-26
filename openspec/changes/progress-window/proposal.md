# Proposal: Progress Window

> **Status:** built on 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `f2f7026`.

## Why

A download that starts in the browser showed nothing on the screen. To see how far it is, the user had to open the main window of Downdeck and find the row. Other download managers show a small window with the progress, and the owner asked for one that fits the design and the flow of Downdeck.

## What Changes

- **One small window for all new downloads.** It opens by itself when a download starts while the user works in another program, and it does not take the focus. It shows the file as a bar with the part of each connection, speed, time left, folder and connections, and it has "Pause", "Resume", "Cancel download", "Try again", "Open" and "Show in folder".
- **Order:** the window that asks where to save comes first. The progress window follows its answer.
- **On by default.** "Do not show again" in the window and a switch in Settings, General turn it off. "Close when done" closes it after the last download.
- **Title and task bar** show the percent, so that a minimized window is enough.
- **The size budget of the desktop interface counts for each window** with all that it loads, no longer for the files of all windows together. The limits stay at 120 KB and 20 KB.
- **Drop basket:** it no longer jumps to the left when it stood near the right edge of the screen.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `high-density-download-ui`: the progress window and its switch.
- `tauri-desktop-shell`: a window that opens without the focus, and its own commands.

## Impact

- **For the Architect:** (1) a fourth window with its own capability file; the gate `check-tauri-security.mjs` holds its exact list. (2) `dm-platform` has one new call with `unsafe`, `raise_without_focus`, because the window library activates a window with each change of "always on top". (3) The size budget is measured for each window.
- **Protocol, daemon, extension, web page:** unchanged. No route, crate, npm runtime dependency, CSP source or permission of the extension is added.
- **Messages of the system** stay. Only for a download that the user sees in the progress window at that moment, no message comes.

## Non-Goals

- One window for each download. Ten downloads would cover the screen.
- A speed limit for one download. The window has the limit for all, like the main window.
- Actions after the download, such as switching off the computer, in this window. The main window has them.
