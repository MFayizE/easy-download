# Tasks: Start with the Computer

- [x] 1.1 Entry for Windows, macOS and Linux. Verify: `cargo test -p dm-platform startup`. The test for Windows uses its own key.
- [x] 1.2 Two commands, only for the main window. Verify: `cargo test startup` in `apps/desktop/src-tauri`, `npm run security:tauri` in `apps/desktop`.
- [x] 1.3 Switch in Settings and on the start screen. Verify: `npx vitest run src/App.test.ts src/lib/settings.test.ts`, `npm run build && npm run smoke`.
- [ ] 1.4 Windows 11, installed application: on, off, off in the Task Manager, start after signing in.
- [ ] 1.5 macOS and Linux by hand.
- [ ] 1.6 Review by the Architect.
