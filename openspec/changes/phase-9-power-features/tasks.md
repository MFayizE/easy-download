# Tasks: Phase 9 — Power-User & Ecosystem Features

## M9.1 — Batch Wildcard Generator & In-Page Video Options
- [x] Add bounded wildcard sequence expander (`[01-24]`, `[001-100:2]`, `[a-z]`, max 500/line, IPv6-safe) to `apps/desktop/src/lib/smartAdd.ts` and `apps/web/src/lib/parseUrls.ts` with unit tests.
- [x] Expose `embed_subtitles`, `embed_chapters`, `embed_thumbnail`, and `allow_playlist` on `Request::EnqueueMedia` in `crates/dm-native-host`.
- [x] Add compact `Subtitles`, `Thumbnail`, and (on playlist URLs) `Playlist` toggles to the in-page video quality dropdown in `apps/extension/src/lib/videoButton.ts`, `videoOffer.ts`, and `background.ts`.

## M9.2 — Live Speed Sparklines & Diagnostics
- [x] Build zero-dependency, pure-SVG `SpeedSparkline.svelte` component (Brand Cobalt stroke, subtle fill, `aria-hidden`, reduced-motion safe).
- [x] Integrate live global throughput sparkline into Desktop `StatusBar.svelte` and per-download speed history sparkline into `InspectorDrawer.svelte`.
- [ ] Add 1-click Connection & Disk Speed Diagnostic check in `NetworkSettings.svelte`.

## M9.3 — Named Download Queues
- [ ] Add `queues` table and `queue_id` column migration in `dm-db` + DTOs in `dm-protocol`.
- [ ] Support per-queue concurrency, speed caps, and schedules in `dm-daemon` scheduler + `/v1/queues` IPC routes.
- [ ] Add Sidebar queue switcher and Queue Manager dialog in Desktop UI.

## M9.4 — Watch Folder & Smart Path Templates
- [x] Implement bounded Watch Folder scanner (`.torrent`, `.metalink`, `.txt`) in `dm-daemon` with non-clobbering `processed/` archival.
- [x] Expand `SmartRouter` filename/path templates (`{category}`, `{host}`, `{year}`, `{month}`, `{day}`, `{title}`, `{ext}`) in `dm-core`.

## M9.5 — FFmpeg Presets & Consented Cookie Handoff for `yt-dlp`
- [x] Add locked FFmpeg conversion presets (`ExtractMp3`, `ConvertMp4H264`, `Trim`) to `dm-postproc`.
- [x] Support ephemeral Netscape cookie file (`write_ephemeral_netscape_cookies` inside `PrivateTempDir`) for consented `yt-dlp` runs (wiped on exit).

## M9.6 — Duplicate/Mirror Pre-Check, LinkGrabber Probing & Mobile PWA Share Target
- [x] Add Web Share Target (`share_target`) to `apps/web/public/manifest.webmanifest` and handle `?shared=` / `?url=` / `?text=` in `apps/web/src/lib/Workspace.svelte` to open `AddUrlDialog` prefilled.
- [ ] Add pre-add duplicate detection prompt and manual mirror attachment on active downloads.
- [ ] Add LinkGrabber live `HEAD` size/online-status probing and 1-hop same-origin crawler.
