# Tasks: Start with the Computer

- [x] 1.1 Entry for Windows, macOS and Linux. Verify: `cargo test -p dm-platform startup`. The test for Windows uses its own key.
- [x] 1.2 Two commands, only for the main window. Verify: `cargo test startup` in `apps/desktop/src-tauri`, `npm run security:tauri` in `apps/desktop`.
- [x] 1.3 Switch in Settings and on the start screen. Verify: `npx vitest run src/App.test.ts src/lib/settings.test.ts`, `npm run build && npm run smoke`.
- [x] 1.4 Windows 11, installed application: on, off, off as in the Task Manager, start in the tray without a window. 8 checks, all right.
- [ ] 1.5 Windows 11: start after a real sign-in.
- [ ] 1.6 macOS and Linux by hand.
- [ ] 1.7 Review by the Architect.
