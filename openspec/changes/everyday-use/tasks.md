# Tasks: Everyday Use

## 1. Daemon

- [x] 1.1 Default folder. Verify: `cargo test -p dm-daemon --lib new_files_go_to_the_downloads_folder_of_the_user`, `cargo test -p dm-platform downloads_folder`, `the_hidden_folder_of_older_versions_is_no_longer_the_default`.
- [x] 1.2 Reasons and missing files in the list. Verify: `the_list_says_why_a_download_failed_and_which_files_are_gone`.
- [x] 1.3 Waiting downloads. Verify: `a_download_that_is_resumed_says_when_it_has_to_wait`.

## 2. Desktop application

- [x] 2.1 Opening files, reasons, dropped links and names of actions. Verify: `npx vitest run` in `apps/desktop`.
- [x] 2.2 Narrow windows. Verify: `npm run smoke` in `apps/desktop`.
- [x] 2.3 Notifications, minimize and the hint about the tray. Verify: `cargo test --lib` in `apps/desktop/src-tauri`.
- [x] 2.4 Notifications, minimize, the hint and the default folder in an installed application on Windows.
- [ ] 2.5 No second message while the main window is in front, and macOS and Linux, in installed applications.

## 3. Before a push

- [ ] 3.1 Review by the Architect.
- [ ] 3.2 Update `docs/design/MASTER.md` (double click, `Enter`, notifications, tray) after the review.
