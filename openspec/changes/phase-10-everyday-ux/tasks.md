# Tasks: Phase 10 — Everyday Comfort

## 1. Desktop application

- [x] 1.1 Speed limit from the bar at the bottom. Verify: `npx vitest run src/App.test.ts`.
- [x] 1.2 Reasons with a next step (`errorRecovery.ts`). "New link" was never offered for a failed download; repaired on 2026-12-25. Verify: `npx vitest run src/lib/errorRecovery.test.ts`.
- [x] 1.3 Backup of rules, schedule, sound and appearance. The import hid its errors; repaired on 2026-12-25. Verify: `npx vitest run src/lib/settingsBackup.test.ts`.
- [x] 1.4 Sound and quiet hours. Verify: `npx vitest run src/lib/qrAndChime.test.ts`.
- [x] 1.5 `get_disk_space` and the free space. Verify: `cargo test` in `apps/desktop/src-tauri`, `npm run security` in `apps/desktop`.
- [x] 1.6 First steps for the browser, the folder and video sites. Verify: `npm run smoke`.
- [x] 1.7 QR code. It showed an address on this computer that no phone can reach; since 2026-12-25 it belongs to a saved computer. Verify: `npx vitest run src/lib/qrAndChime.test.ts`.
- [x] 1.8 Filters by date and size. They looked only at the loaded rows; since 2026-12-25 the daemon answers them. Verify: `cargo test -p dm-db`, `npx vitest run src/App.test.ts`.

## 2. Browser extension

- [x] 2.1 "Hide on this site" and "Show again". Verify: `npx vitest run` in `apps/extension`.

## 3. Removed on 2026-12-25

- [x] 3.1 "Auto-sort by category": the setting was saved and never read. Rules do this work.
- [x] 3.2 The chips "Video", "Software" and others above the list: they used names of categories that do not exist. The sidebar has the real ones.
- [x] 3.3 Named queues in the sidebar and in the backup: they were only names in the window. See `phase-9-power-features`, task 7.1.

## 4. Specifications

- [x] 4.1 Specs for what is there. Verify: `openspec validate phase-10-everyday-ux --strict`.
