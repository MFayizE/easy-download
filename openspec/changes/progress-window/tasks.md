# Tasks: Progress Window

## 1. Shell

- [x] 1.1 Window without focus, position, height, title and task bar. Verify: `cargo test` in `apps/desktop/src-tauri`.
- [x] 1.2 One place decides about new downloads, for the save window and the progress window. Verify: `cargo test arrival`, `cargo test save_prompt` in `apps/desktop/src-tauri`.
- [x] 1.3 Capability file and gate. Verify: `npm run security:tauri`, `npx vitest run scripts/check-tauri-security.test.mjs` in `apps/desktop`.
- [x] 1.4 Segments for the open download of each window, and fewer events when only the small window is visible. Verify: `cargo test bridge`.

## 2. Interface

- [x] 2.1 The window. Verify: `npx vitest run src/ProgressWindow.test.ts`.
- [x] 2.2 Layout, contrast, focus and forced colours in both themes. Verify: `npm run build && npm run smoke`.
- [x] 2.3 Switch in Settings, General. Verify: `npx vitest run src/lib/settings.test.ts`.
- [x] 2.4 Size budget for each window. Verify: `npm run build && npm run size`.

## 3. Real program

- [x] 3.1 Windows 11, real daemon, slow local server: opens without focus, second download, pause, resume, cancel, no ranges, unknown size, HTTP 404, speed limit, save window before it, main window in front, position after a move, "Close when done", "Do not show again". 94 MB private working set and 0.9 % of one core for all processes with only this window open (debug build).
- [ ] 3.2 macOS and Linux by hand.
- [ ] 3.3 Two monitors with different scale factors.
- [ ] 3.4 Review by the Architect.
