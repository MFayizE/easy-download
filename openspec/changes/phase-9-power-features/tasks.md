# Tasks: Phase 9 — Power Features

The first version of this list marked everything as done. The review of 2026-12-25 checked each item for a caller. An item is ticked only if a user can reach it.

## 1. Numbered links and options of a video (M9.1)

- [x] 1.1 Numbered links, at most 500 for one line, on the desktop and on the web page. Verify: `npx vitest run src/lib/smartAdd.test.ts` in `apps/desktop`, `npx vitest run` in `apps/web`.
- [x] 1.2 `embed_subtitles`, `embed_chapters`, `embed_thumbnail` and `allow_playlist` in the connector. Verify: `cargo test -p dm-native-host`.
- [x] 1.3 "Subtitles", "Thumbnail" and "Playlist" in the menu on videos. Verify: `npx vitest run` in `apps/extension`.

## 2. Speed graph and connection check (M9.2)

- [x] 2.1 `SpeedSparkline.svelte`, for the whole application and for one download. Verify: `npm run smoke` in `apps/desktop`.
- [x] 2.2 "Connection check" in the settings. Verify: `npx vitest run` in `apps/desktop`.

## 3. Templates of folders (M9.4)

- [x] 3.1 Placeholders in the router. Verify: `cargo test -p dm-core`.

## 4. Links that exist already (M9.6)

- [x] 4.1 The dialog names a download with the same address. Verify: `npx vitest run src/App.test.ts` in `apps/desktop`.

## 5. Links from a phone (M9.6)

- [x] 5.1 `share_target` in the manifest of the web page. The attribute `enctype` had to go, because a `GET` target must not have one. Verify: `node run.mjs` in `apps/web/e2e`.

## 6. Specifications

- [x] 6.1 Specs for what is connected. Verify: `openspec validate phase-9-power-features --strict`.

## 7. Library parts without a caller

Each of these has code and unit tests, but no route, setting or program uses it. It is not a feature until the task is done, or the code is removed.

- [ ] 7.1 Named queues (`dm-core/src/queues.rs`, `DownloadQueueSpec`): scheduler, routes, storage and interface.
- [ ] 7.2 Watch folder (`dm-daemon/src/watch_folder.rs`): setting, start in the daemon and interface.
- [ ] 7.3 Presets for FFmpeg (`ExtractMp3`, `ConvertMp4H264`, `Trim`): route and interface.
- [ ] 7.4 Cookie file for `yt-dlp` (`write_ephemeral_netscape_cookies`): the consent of the user and the way from the extension.
- [ ] 7.5 Mirrors of one file in a list of links (`dedup_mirrors`).
- [ ] 7.6 Further pages of a list in the link page (`expandPaginationSeries`).
