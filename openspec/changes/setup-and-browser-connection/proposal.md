# Proposal: Setup and Browser Connection

> **Status:** DRAFT for the Architect. The owner approved this part of the audit on 2026-12-24. Committed to `main` on 2026-12-25 before the review of the Architect. Baseline: commit `d0d29cf` with the open changes `browser-capture-without-setup`, `reliable-downloads` and `everyday-use`.

## Why

A user who connects a browser has to do two things: register the connector and add the extension. The application knew only the first one:

1. The settings said "Connected" as soon as a file and a registry value existed, also without any extension.
2. A release build accepts no extension of Chrome or Edge until the stores give their IDs. It said "Connected" all the same.
3. The card with the first steps went away after the first download, although no browser was connected.
4. The welcome page of the extension said "Your downloads now go to Downdeck" without a connection.
5. "Disconnect" for Brave on Windows also disconnected Chrome, without a word.
6. Messages of the popup were only for screen readers.
7. The mark "!" on the icon had several meanings and no explanation.
8. A right click and LinkGrabber failed when Downdeck did not run.

## What Changes

- **"Connected" means that the extension has reached the connector.** Before that the state is "Waiting for the extension", with the next step.
- **"Not available yet"** for browsers whose extension this build cannot accept. They are not offered.
- **Browsers of this computer first.** The others are in a folded list.
- **The first steps stay** above the list until one browser works or the user dismisses them.
- **Shared entries are named** before they are removed.
- **The welcome page** shows the missing steps when the connector is missing.
- **Popup messages are visible**, and the icon explains its mark.
- **A right click and LinkGrabber start Downdeck** when it does not run.

`native_host_status` returns four more fields. No command, route, permission, crate or npm dependency is added. The `windows-sys` feature `Win32_System_Diagnostics_ToolHelp` is enabled, and `Cargo.lock` does not change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `native-host-registration`: contact of the extension, browsers of this computer and shared entries.
- `high-density-download-ui`: first steps.
- `extension-download-capture`: welcome page, messages, icon and start of Downdeck.

## Impact

- **For the Architect:** the connector writes one file of one byte per browser into its own data folder. The rule that nothing is written before the user agrees still holds for manifests and the registry.
- **ADRs affected but unchanged:** ADR-010 (connector) and ADR-012 (registration).

## Non-Goals

- Links between the application and the stores. No store listing exists.
- Removing the browser entries during uninstallation.
- Log files, update channels and a user manual.
