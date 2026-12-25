# Proposal: Phase 10 — Everyday Comfort

> **Status:** done, corrected on 2026-12-25. The review found parts that looked finished and did not work. They were repaired or removed by `product-redesign`; `tasks.md` names them. The Architect has not reviewed this change yet.

## Why

Some everyday steps took too long or were hard to understand: a speed limit was deep in the settings, the button on videos could not be hidden on one site, an error was a code, and the settings could not be taken to another computer.

## What Changes

- **Speed limit from the bar at the bottom.**
- **"Hide on this site"** in the menu of the button on videos, and a way to show it again.
- **A card in the details that says what went wrong** and offers the step that helps.
- **Backup** of rules, schedule, sound and appearance as a file, without secrets.
- **First steps** for the browser, the folder and video sites.
- **A sound** when downloads are complete, with quiet hours. It is off at first.
- **Free space** of the download folder, with a warning when it is low.
- **QR code** for the address of a saved computer, made without any request.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `high-density-download-ui`: speed limit, reasons with a next step, backup, sound, free space and QR code.
- `stream-sniffer-and-linkgrabber-v2`: hiding the button on one site.

## Impact

- One command is added to the shell: `get_disk_space`. It takes no path.
- **ADRs affected but unchanged:** ADR-005 (desktop shell), ADR-011 (extension).
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged. No npm runtime dependency and no crate is added.

## Non-Goals

- Secrets in a backup, a backup in the cloud, and sounds from files of the user.
