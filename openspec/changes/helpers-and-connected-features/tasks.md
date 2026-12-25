# Tasks: Helpers, First Start and Connected Features

## 1. Helpers

- [x] 1.1 `FFmpeg` as a pinned build, with all files of its folder. Verify: `cargo test -p dm-postproc --test m72_sidecars`.
- [x] 1.2 Progress of an installation, and the choice of the installer in the shell. Verify: `cargo test` in `apps/desktop/src-tauri`.
- [x] 1.3 Look of the installers and the page with the ticks. Verify: `node scripts/installer-art.mjs`, then build and open the installer.
- [ ] 1.4 Real downloads of the three helpers on Windows from the ticks.

## 2. First start

- [x] 2.1 Start screen and counts in the bar. Verify: `npm run smoke` in `apps/desktop`.
- [x] 2.2 The windows listen to the shell before they ask it for the state. A daemon that became ready between the two left the main window at "Waiting for the download service…" with an empty list. Verify: `npx vitest run src/App.test.ts` in `apps/desktop`.

## 3. Archives

- [x] 3.1 Choice, folder and password for one archive. Verify: `cargo test -p dm-daemon --test m75`, `cargo test -p dm-postproc --test archive_security`.
- [x] 3.2 Save window, list, details and "Add download". Verify: `npx vitest run src/lib/afterDownload.test.ts src/SavePrompt.test.ts` in `apps/desktop`.

## 4. Parts of Phase 9

- [x] 4.1 Named queues and the watch folder. Verify: `cargo test -p dm-daemon --test m73`.
- [x] 4.2 MP3, MP4 and cutting. Verify: `cargo test -p dm-daemon --lib convert`, `cargo test -p dm-postproc convert`, `cargo test -p dm-postproc --test m42_security`.
- [x] 4.3 Several addresses for one file. Verify: `cargo test -p dm-daemon --lib`.
- [x] 4.4 Further pages in the link page. Verify: `npx vitest run src/lib/morePages.test.ts` in `apps/extension`.

- [x] 4.5 All of this in the real window with a real daemon, FFmpeg included: extraction with and without a password, extraction planned during a download, a queue, the watch folder, cutting a video, a second address after a failing first one. MP3 and MP4 need the FFmpeg build of 1.4.
- [x] 4.6 Findings of the security check of 2026-12-25, listed in the threat model: `yt-dlp` behind `GuardProxy`, limits for archives, watch folder, libraries beside programs, owner of the pipe, native question before a program runs. Verify: `cargo test --workspace`, `cargo test` in `apps/desktop/src-tauri`.

## 5. Release checks

- [x] 5.1 Contract of the new fields. Verify: `cargo test -p dm-protocol --test desktop_contract`, `npx vitest run src/lib/contract.test.ts`.
- [ ] 5.2 All jobs of the CI, with the size of each installer. A local build of the Windows installer has 9,018,691 B, which is 554,887 B more than after Phase 7. `release.yml` stops above 320,000 B. Before this change it was 368,998 B already. The limit was made for Phase 8 and needs a decision before the next release run.
- [ ] 5.3 Look of the MSI installer and of the disk image on real systems.
- [ ] 5.4 Review by the Architect.
