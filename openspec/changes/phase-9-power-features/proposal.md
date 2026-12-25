# Proposal: Phase 9 — Power Features

> **Status:** partly connected. The review of 2026-12-25 found that several parts of this change exist only as tested library code that no program calls. This text and `tasks.md` were corrected on the same day. What the application really does is in `specs/`. The Architect has not reviewed this change yet.

## Why

Downdeck lacked some things that users of IDM, JDownloader 2, AB Download Manager and Downie know: lists of numbered links, a graph of the speed, options for a video, and links that a phone shares with the server.

## What Changes

Connected and in use:

- **Numbered links:** `part[01-24].rar`, `[a-z]` and `[001-100:2]` stand for up to 500 links, on the desktop and on the web page.
- **Options in the menu on videos:** subtitles, thumbnail, and the whole playlist where there is one.
- **Speed graph** of the last minute, for all downloads and for one.
- **Folder templates of rules** also know `{category}`, `{host}`, `{year}`, `{month}`, `{day}` and `{title}`.
- **A link that is already in the list** is named before it is added again.
- **Links shared from a phone** open "Add download" of the installed web page.

Library code only, without any caller (see `tasks.md`, section 7):

- The cookie file for `yt-dlp`.

Named queues, the watch folder, the presets for FFmpeg, mirrors and the further pages of the link page were connected later, by `helpers-and-connected-features`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `high-density-download-ui`: numbered links, the speed graph and duplicates.
- `remote-web-ui`: shared links.
- `routing-scheduling-and-throttling`: placeholders of templates.
- `stream-sniffer-and-linkgrabber-v2`: options in the menu on videos.

## Impact

- **ADRs affected but unchanged:** ADR-004 (IPC), ADR-011 (extension).
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged. No npm runtime dependency and no crate is added.

## Non-Goals

- No interface for the parts that are not connected. An interface that promises what the engine does not do was removed by `product-redesign`.
