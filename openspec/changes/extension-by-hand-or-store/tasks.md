# Tasks: The Extension by Hand or from a Store

## 1. Extension and gate

- [x] 1.1 Manual key, carried copy and gate R-8. Verify: `npm run build:manual`, `npm run security` and `npx vitest run scripts` in `apps/extension`.
- [x] 1.2 Reload after an update. Verify: `npx vitest run src/lib/freshCode.test.ts`.

## 2. Connector and desktop shell

- [x] 2.1 Accepted ID and lists in existing manifests. Verify: `cargo test -p dm-native-host`.
- [x] 2.2 Embedded files and commands. Verify: `cargo test extension_files` in `apps/desktop/src-tauri`.

## 3. Application

- [x] 3.1 Guide, button to the store and words for each state. Verify: `npx vitest run` and `npm run smoke` in `apps/desktop`.

## 4. Real systems

- [x] 4.1 Real Chromium: the folder gets the expected ID, stays after a restart, and runs new code after an update.
- [x] 4.2 Installed application on Windows with Brave 159 in a profile of its own: guide to "Connected", with "Load unpacked".
- [ ] 4.3 A real drag of the folder with the mouse, and Chrome and Edge with the carried extension.
- [ ] 4.4 macOS and Linux.

## 5. Store of Edge

- [x] 5.1 Texts, pictures, privacy text and steps for the owner.
- [ ] 5.2 The owner submits the package. Afterwards: ID into `PRODUCTION_CHROMIUM_IDS`, address into `STORE_PAGES`.

## 6. Before a push

- [ ] 6.1 Review by the Architect.
