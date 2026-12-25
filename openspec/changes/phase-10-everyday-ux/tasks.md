# Tasks: Phase 10 — Effortless Everyday UX & Delight

- [x] Add 1-click Status Bar Speed Limiter popover (`Unlimited`, `Turtle 512 KB/s`, `1 / 5 / 10 / 25 MB/s`) in `apps/desktop/src/lib/components/StatusBar.svelte` and wire `onSetSpeedLimit` in `App.svelte`.
- [x] Add per-site `"Hide on this site"` mute (`videoButtonMutedHosts`) in `apps/extension/src/lib/types.ts`, `settings.ts`, `videoOffer.ts`, `videoButton.ts`, `entrypoints/background.ts`, and restore button in `entrypoints/popup/App.svelte`.
- [x] Add plain-English Error Recovery card helper (`apps/desktop/src/lib/errorRecovery.ts` + unit tests) and integrate into `InspectorDrawer.svelte`.
- [x] Add Copy Link quick-action on completed rows in `DownloadTable.svelte`.
- [x] Add inline Quick-Filter category chips (`Video`, `Archives`, `Software`, `Documents`, `Audio`, `Today`, `Large > 100 MB`) and Recent Clipboard Links tray (`<= 5` session links) in `App.svelte`.
- [x] Add secret-free Settings, Rules, Schedule & Queues JSON backup export/import (`apps/desktop/src/lib/settingsBackup.ts`), Auto-Sort by Category, Offline SVG QR code (`apps/desktop/src/lib/qrSvg.ts`) for Mobile Companion PWA, and live Web Audio Completion Sound / Quiet Hours (`apps/desktop/src/lib/chime.ts`) in `GeneralSettings.svelte` and `App.svelte`.
- [x] Add least-privilege `get_disk_space` Tauri command (`commands.rs`, `lib.rs`, `build.rs`, `capabilities/default.json`) and live free-space readout with low-space warning in `StatusBar.svelte`.
- [x] Upgrade `EmptyDeck.svelte` First Steps into a 3-step onboarding card (Browser, Default Folder, Video Downloads `yt-dlp`).
- [x] Verify all Desktop (Rust + Vitest + build + Tauri security), Web parity, and Extension tests, builds, and security gates.
