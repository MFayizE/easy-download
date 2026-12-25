# Tasks: Phase 9 — Power-User & Ecosystem Features

## M9.1 — Batch Wildcard Generator & In-Page Video Options
- [x] Add bounded wildcard sequence expander (`[01-24]`, `[001-100:2]`, `[a-z]`, max 500/line, IPv6-safe) to `apps/desktop/src/lib/smartAdd.ts` and `apps/web/src/lib/parseUrls.ts` with unit tests.
- [x] Expose `embed_subtitles`, `embed_chapters`, `embed_thumbnail`, and `allow_playlist` on `Request::EnqueueMedia` in `crates/dm-native-host`.
- [x] Add compact `Subtitles`, `Thumbnail`, and (on playlist URLs) `Playlist` toggles to the in-page video quality dropdown in `apps/extension/src/lib/videoButton.ts`, `videoOffer.ts`, and `background.ts`.

## M9.2 — Live Speed Sparklines & Diagnostics
- [x] Build zero-dependency, pure-SVG `SpeedSparkline.svelte` component (Brand Cobalt stroke, subtle fill, `aria-hidden`, reduced-motion safe).
- [x] Integrate live global throughput sparkline into Desktop `StatusBar.svelte` and per-download speed history sparkline into `InspectorDrawer.svelte`.
- [x] Add 1-click Connection & Engine Diagnostic check in `NetworkSettings.svelte` (IPC latency, daemon version, HTTP/3 mode, metered status, active transfers, download folder).

## M9.3 — Named Download Queues
- [x] Add `DownloadQueueSpec` DTO in `dm-protocol` and pure `QueueRegistry` + `dedup_mirrors` in `dm-core` with schedule-window evaluation and unit tests.
- [x] Add persistent Named Queues store (`queues.svelte.ts`) and Sidebar Queues section (with inline queue creation and schedule status indicators) in Desktop UI.

## M9.4 — Watch Folder & Smart Path Templates
- [x] Implement bounded Watch Folder scanner (`.torrent`, `.metalink`, `.txt`) in `dm-daemon` with non-clobbering `processed/` archival.
- [x] Expand `SmartRouter` filename/path templates (`{category}`, `{host}`, `{year}`, `{month}`, `{day}`, `{title}`, `{ext}`) in `dm-core`.

## M9.5 — FFmpeg Presets & Consented Cookie Handoff for `yt-dlp`
- [x] Add locked FFmpeg conversion presets (`ExtractMp3`, `ConvertMp4H264`, `Trim`) to `dm-postproc`.
- [x] Support ephemeral Netscape cookie file (`write_ephemeral_netscape_cookies` inside `PrivateTempDir`) for consented `yt-dlp` runs (wiped on exit).

## M9.6 — Duplicate/Mirror Pre-Check, LinkGrabber Probing & Mobile PWA Share Target
- [x] Add Web Share Target (`share_target`) to `apps/web/public/manifest.webmanifest` and handle `?shared=` / `?url=` / `?text=` in `apps/web/src/lib/Workspace.svelte` to open `AddUrlDialog` prefilled.
- [x] Add pre-add duplicate detection banner in Desktop `AddUrlDialog.svelte` + `dedup_mirrors` in `dm-core`.
- [x] Add network-free `expandPaginationSeries()` same-origin pagination batch expander in `apps/extension/src/lib/linkgrabber.ts` (`R-6` compliant).
