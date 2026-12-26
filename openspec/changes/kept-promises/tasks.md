# Tasks: Kept Promises

## 1. Update

- [x] 1.1 `downdeck-daemon --stop`, `replaced` and `can_restart`. Verify: `cargo test -p dm-daemon`.
- [x] 1.2 The application replaces an outdated background program. Verify: `cargo test --lib daemon` in `apps/desktop/src-tauri`.
- [ ] 1.3 Installer and uninstaller. Verify: install version 0.1.0, start a download, install the new one in the same folder: new files, new process, the download goes on.

## 2. Speed limit of one download

- [x] 2.1 Own pacer, stored value, change while it runs. Verify: `cargo test -p dm-daemon --test m73 line`.
- [x] 2.2 Command line and application. Verify: `cargo test -p dm-cli`, `npx vitest run` in `apps/desktop`.

## 3. FTP and options

- [x] 3.1 Permission for plain FTP from the request to the job and after a restart. Verify: `cargo test -p dm-daemon --test m73 line`.
- [x] 3.2 All options of `downdeck add` are sent. Verify: `cargo test -p dm-cli`.
- [x] 3.3 Question in the window for new downloads. Verify: `npx vitest run` in `apps/desktop`.

## 4. End

- [x] 4.1 README tells only what works.
- [ ] 4.2 Review by the Architect.
