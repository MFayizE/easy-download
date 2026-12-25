# Proposal: Product Redesign

> **Status:** built on 2026-12-25 at the request of the owner, who gave the approval for all decisions about the design in advance. The Architect has not reviewed it yet. Baseline: commit `31965ba`.

## Why

A review of the commits `70d7b11` to `31965ba` and of every screen found three kinds of problems.

**The interface promised what the engine does not do.** Named queues, "Auto-sort by category", chips for categories that do not exist, filters that looked only at the loaded rows, and a QR code that no phone can use.

**The interface was hard to read and in places broken.** The add dialog hid its own buttons in a small window, the state of a download was cut off, the reason of a failure looked like a tag, the graph showed three seconds, and controls lay outside of the window at `720 px`. The desktop checks had failed since Phase 9.

**It looked put together.** Boxes inside boxes, pills, up to four different heights of a button in one bar, one font for text and one for numbers, and other words for the same thing in the application, the web page and the extension.

## What Changes

- **A design system with one idea:** downloads land on "the deck", one dark bar at the bottom. Tokens, controls, type and motion are described in `docs/design/MASTER.md`, which is new.
- **Desktop:** a quieter sidebar, one field that searches and takes links, a bar above the list that becomes the bar for the selection, one column for the status, the details beside the list, settings as rows with switches, a palette that finds each setting.
- **Web page:** the same layout, words and controls; on a phone a strip of views, rows with two lines and details from below.
- **Extension:** popup, settings, welcome page and link page with the same system, now with the font of the brand from its own package.
- **Filters by date and size** are answered by the daemon and cover the whole list.
- **Removed:** the parts without a function (see `phase-9-power-features` and `phase-10-everyday-ux`).
- **Structure:** the desktop components are in folders for the shell, the list, the details, the dialogs and the settings. Files that the desktop and the web page share are checked to be the same.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `brand-identity`: the font of the extension.
- `high-density-download-ui`: list, view bar, deck, details, settings, palette, empty list and contrast.
- `remote-web-ui`: layout for phones, deck and counts.
- `extension-download-capture`: popup.
- `daemon-ipc-and-cli`: filters of the list.

## Impact

- **For the Architect:** the rows are higher (46 px with a second line, 34 px without), the extension no longer uses the fonts of the system, and `MASTER.md` is replaced as a whole.
- **Stored settings of the window** stay valid. A sort by the old column "progress" becomes a sort by status.
- `GET /v1/downloads` gets optional parameters. Older clients work as before. `POLICY_ROWS` stays at 72.
- **ADRs affected but unchanged:** ADR-004 (IPC), ADR-005 (desktop shell), ADR-011 (extension), ADR-029 (web page). ADR-040 changes in one point: the extension also contains the font.
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged. The size of the interface is measured in `design.md`. No npm runtime dependency, crate, permission or CSP source is added.
- **Order of archiving:** after `reliable-downloads`, `everyday-use`, `setup-and-browser-connection`, `browser-capture-without-setup`, `phase-9-power-features` and `phase-10-everyday-ux`, because this change modifies requirements that they add.

## Non-Goals

- Connecting the library parts of Phase 9 (queues, watch folder, presets, cookie file).
- An own title bar, other themes, translations.
