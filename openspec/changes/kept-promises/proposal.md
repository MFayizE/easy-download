# Proposal: Kept Promises

> **Status:** in work since 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `04fb69b`.

## Why

Three things that the README or the command line promise do not work. Magnet links and sharing have their own plan, `complete-torrents`.

- After an update on Windows the old background program goes on, with the old errors, until the next sign-in. The installer cannot replace files that are in use.
- `downdeck add --max-bps 5M` stores the number and does nothing with it.
- Plain FTP is refused also when the user allows it, because the permission is dropped on the way. `--s3-endpoint` and `--s3-region` are dropped in the same place.

## What Changes

- **An update takes effect at once.** The installer asks the background program to end and replaces all files, also those that the browser still uses. When the application finds a background program that is older than itself, or whose file was replaced, it starts the new one. Downloads go on where they were.
- **A speed limit for one download,** from the command line, in the window for new downloads and later in the details, also while it runs and after a restart.
- **Plain FTP works when the user allows it** for that download. The application says that name, password and file are not encrypted.
- **All options of `downdeck add` arrive.**

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `tauri-desktop-shell`: the background program is replaced after an update.
- `routing-scheduling-and-throttling`: speed limit of one download.
- `sftp-and-ftps-drivers`: permission for plain FTP.
- `daemon-ipc-and-cli`: new optional fields.

## Impact

- **For the Architect:** (1) `installer-hooks.nsh` gets steps before the files are copied and before they are removed. The template of Tauri stays as it is. (2) `HealthResponse` gets two optional fields. (3) `downdeck-daemon --stop` ends the running one.
- **Routes, crates, npm dependencies, Content Security Policy:** unchanged.

## Non-Goals

- The MSI package leaves the replacement of files in use to Windows, which asks or does it at the next start of the computer. After that the check of the application does the rest.
