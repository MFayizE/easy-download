# Tasks: Setup and Browser Connection

## 1. Connector and desktop shell

- [x] 1.1 Contact, browsers of this computer and shared entries. Verify: `cargo test -p dm-native-host --lib`, `cargo test -p dm-platform the_program_that_started`, `cargo test browser_status` in `apps/desktop/src-tauri`.

## 2. Application

- [x] 2.1 Settings and first steps. Verify: `npx vitest run` and `npm run smoke` in `apps/desktop`.

## 3. Extension

- [x] 3.1 Welcome page, visible messages, words for the icon and start of Downdeck. Verify: `npx vitest run` in `apps/extension`.

## 4. Real systems

- [x] 4.1 Installed application on Windows with Edge: "Connected" after a real contact.
- [ ] 4.2 macOS and Linux.

## 5. Before a push

- [ ] 5.1 Review by the Architect.
