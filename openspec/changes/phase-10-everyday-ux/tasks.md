# Tasks: Phase 10 — Effortless Everyday UX & Delight

- [x] Add 1-click Status Bar Speed Limiter popover (`Unlimited`, `Turtle 512 KB/s`, `1 / 5 / 10 / 25 MB/s`) in `apps/desktop/src/lib/components/StatusBar.svelte` and wire `onSetSpeedLimit` in `App.svelte`.
- [x] Add per-site `"Hide on this site"` mute (`videoButtonMutedHosts`) in `apps/extension/src/lib/types.ts`, `settings.ts`, `videoOffer.ts`, `videoButton.ts`, `entrypoints/background.ts`, and restore button in `entrypoints/popup/App.svelte`.
- [x] Add plain-English Error Recovery card helper (`apps/desktop/src/lib/errorRecovery.ts` + unit tests) and integrate into `InspectorDrawer.svelte`.
- [x] Add Copy Link quick-action on completed rows in `DownloadTable.svelte`.
- [x] Add inline Quick-Filter category chips (`Video`, `Archives`, `Software`, `Documents`, `Audio`) and Recent Clipboard Links tray (`<= 5` session links) in `App.svelte`.
- [x] Add secret-free Settings & Queues JSON backup export/import (`apps/desktop/src/lib/settingsBackup.ts`), Auto-Sort by Category, Mobile Companion PWA guidance, and Completion Sound / Quiet Hours toggles in `GeneralSettings.svelte`.
- [x] Upgrade `EmptyDeck.svelte` First Steps into a 3-step onboarding card (Browser, Default Folder, Video Downloads `yt-dlp`).
- [x] Verify all Desktop, Web, and Extension tests, builds, token parity, and security gates.
