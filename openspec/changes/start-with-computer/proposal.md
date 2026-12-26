# Proposal: Start with the Computer

> **Status:** built on 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `f2f7026`.

## Why

Downdeck started only when the user opened it or when the browser handed over a download. Planned downloads, queues with a start time and downloads that were not complete waited until then. The owner asked for a start with the system.

## What Changes

- **A switch "Start with the computer"** in Settings, General, Behaviour, and a box beside the last button of the start screen, which a new user sees once. It is off until the user turns it on.
- **It starts without a window,** only with the icon in the tray, through the existing `--background`.
- **The system is the only place that knows the state.** When the user turns the entry off in the Task Manager or in the settings of the system, the switch in Downdeck is off too.
- **After an update** the entry gets the new place of the program, if it has changed.
- **The uninstaller for Windows** removes the entry. The template of Tauri does that already for an entry with the product name.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `tauri-desktop-shell`: the entry in the system and its two commands.
- `high-density-download-ui`: the switch.

## Impact

- **For the Architect:** (1) two new commands for the main window, `get_start_with_computer` and `set_start_with_computer`. (2) `dm-platform` can read, write and delete a named value under `HKEY_CURRENT_USER`; before, only the default value of a key.
- **Crates, plugins of Tauri, npm dependencies, protocol, daemon, installer template:** unchanged. The plugin `autostart` was not used, because it is a new crate.

## Non-Goals

- An entry for all users of the computer. It would need administrator rights.
- A tick in the installer. The start screen asks right after it.
- A start before the user signs in. The packages for servers have a service for that.
