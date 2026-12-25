# Proposal: Helpers, First Start and Connected Features

> **Status:** built on 2026-12-25 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `a12dc3e`.

## Why

**Videos needed a second installation.** Downdeck works with `yt-dlp`, Deno and `FFmpeg`, but a user had to find that out in the settings, and `FFmpeg` had to come from another place. The owner asked for one installer, with the look of Downdeck, that asks about them.

**Nobody saw whether the browsers are connected.** The answer was only in the settings.

**Tested parts of Phase 9 had no caller:** named queues, the watch folder, the recipes for `FFmpeg`, mirrors, and further pages in the link page.

**Archives could be extracted only by a switch for all of them,** in the settings, and without a password for one archive.

## What Changes

- **Installer:** the look of Downdeck, and one page with two ticks for the free helpers. Nothing is loaded without a tick, and no helper is part of the installer.
- **`FFmpeg`** can be installed by Downdeck on Windows, as the LGPL build, by its SHA-256.
- **Start screen,** once: which browsers are connected, how to connect the others, and the same two ticks. It is the place for the question on macOS, on Linux and after the MSI installer.
- **Bar at the bottom:** how many browsers are connected and how many helpers are ready. A click opens the settings or the list of helpers.
- **Archives:** extract one now or when it is complete, with a password, from the save window, the list, the details and "Add download". Each archive gets a folder of its own.
- **Named queues, the watch folder, MP3, MP4 and cutting, several addresses for one file:** connected from the daemon to the window.
- **Link page of the extension:** collects the links of the other pages of a list.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `media-sidecars-and-preview`: installation of `FFmpeg`, the question about helpers, new files from a complete one.
- `brand-identity`: look of the installers.
- `high-density-download-ui`: start screen, counts in the bar, actions of a row.
- `safe-archive-extraction`: choice for one archive, its folder and its password.
- `routing-scheduling-and-throttling`: named queues and the watch folder.
- `metalink-and-multi-mirror`: a list of addresses as mirrors.
- `linkgrabber-and-smart-refresh`: further pages.

## Impact

- **For the Architect:** (1) the installer has hooks of its own in `src-tauri/windows/installer-hooks.nsh`; the template of Tauri is not copied. (2) `FFmpeg` comes from `BtbN/FFmpeg-Builds`, because the project itself publishes only source code. (3) The link page may ask for the access to one website; it uses the optional permission that the manifest already has.
- **Protocol:** optional fields and one new event, `ActionsChanged`. Older clients work as before. There is no new route, and `POLICY_ROWS` stays at 72.
- **ADRs affected but unchanged:** ADR-004 (IPC), ADR-005 (desktop shell), ADR-011 (extension) and the rule that no helper is bundled.
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged. No crate, npm runtime dependency, permission of the extension or CSP source is added.
- **Order of archiving:** after `product-redesign`.

## Non-Goals

- **Cookies of the browser for `yt-dlp`.** They need a new permission of the extension and a consent of their own (task 7.4 of `phase-9-power-features`).
- Extraction and queues in the web page and in the popup of the extension.
- `FFmpeg` through Downdeck on macOS and Linux. The start screen names the way with the package manager of the system.
