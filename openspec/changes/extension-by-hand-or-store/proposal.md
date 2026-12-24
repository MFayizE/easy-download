# Proposal: The Extension by Hand or from a Store

> **Status:** DRAFT for the Architect. The owner approved this on 2026-12-24. Committed to `main` on 2026-12-25 before the review of the Architect. Nothing is published. Baseline: commit `d0d29cf` with the open changes up to `setup-and-browser-connection`.

## Why

Nobody can use Downdeck with a browser today. No store has the extension, and a release build accepts no Chromium extension until a store gives an ID. The owner wants a way that is free and simple:

- The stores of Edge and Firefox are free for the publisher. The Chrome Web Store asks for one payment.
- Chrome and Brave on Windows install extensions only from the Chrome Web Store. The one other way is the developer mode of the browser.

## What Changes

- **The application carries the extension**, as the production build with a fixed public key.
- **A guide with three steps** helps to add it in Edge, Chrome, Brave and Chromium: open the page, switch on developer mode, drag the folder there. The guide sees by itself when the extension works.
- **A release build accepts the ID of this extension**, next to the IDs of the stores.
- **A button to the store** takes the place of the guide as soon as a page exists. The addresses are compiled in. The list is empty now.
- **An update of the application updates the folder**, and the extension loads itself again when it runs old code.
- **Firefox shows "Not available yet"** until it is in the store of Mozilla, because Firefox accepts no unsigned extension for good.

Two commands are added, `open_extension_folder` without arguments and `open_extension_store` with the name of a browser. No crate, npm dependency, permission of the extension or route is added, and no lock file changes.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `native-host-registration`: adding the extension from the application.
- `extension-release-and-security-gates`: the carried copy, its key and its ID.

## Impact

- **For the Architect:** a release build accepts a Chromium extension for the first time. See section 2 of the design. The gate that keeps the development ID out of release builds is unchanged.
- **Release pipeline:** every desktop job builds the extension first. A release build without it fails.
- **ADRs to amend after review:** ADR-010 (accepted callers) and `07_SECURITY_THREAT_MODEL.md`.

## Non-Goals

- Publishing. The owner opens the accounts and submits.
- Installing the extension through policies or registry keys. This needs administrator rights or marks the browser as managed.
