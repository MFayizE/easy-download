# Tasks: Browser Capture Without Setup

## 1. Daemon and connector

- [x] 1.1 Received bytes of a running download. Verify: `cargo test -p dm-daemon received_bytes_are_reported_before_the_first_block_is_stored`.
- [x] 1.2 `move_file` for `relink`. Verify: `cargo test -p dm-daemon a_folder_chosen_during_or_after_the_download_is_where_the_file_goes`.
- [x] 1.3 Comparison, end with the browser, start of the application. Verify: `cargo test -p dm-native-host`.
- [x] 1.4 An update of the application reaches the registered connector. Verify: `cargo test -p dm-native-host register`.

## 2. Desktop application

- [x] 2.1 Save window, its switch and `--background`. Verify: `cargo test` in `apps/desktop/src-tauri`, `npx vitest run` in `apps/desktop`.
- [x] 2.2 Capability file and gate. Verify: `node scripts/check-tauri-security.mjs` and its tests.

## 3. Extension

- [x] 3.1 Capture without a permission, hold, compare, take back. Verify: `npm test` in `apps/extension`.
- [x] 3.2 Button on videos and welcome page. Verify: `npm test`, `node e2e/welcome.mjs`.
- [x] 3.3 Rule R-2. Verify: `npm run security`.
- [x] 3.4 The button ignores events of the page, and a click while the page hides it. Verify: `npx vitest run src/lib/videoButton.test.ts` in `apps/extension`.

## 4. Together

- [x] 4.1 Real Chromium, connector, daemon and application: fast, slow, range-less, one-time, small, size-less, changed and `POST` downloads; video button; save window.
- [x] 4.2 Capture and save window with the installed build in Edge.
- [ ] 4.3 The owner tests it and agrees to a push.
- [ ] 4.4 Accept the amendments of ADR-010, ADR-013 and ADR-015.
- [ ] 4.5 Change the purpose texts of `extension-download-capture` and `stream-sniffer-and-linkgrabber-v2` when this change is archived.
- **Exit:** all CI jobs green and the Architect's sign-off.

  ```bash
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny check
  openspec validate --all --strict
  ```
