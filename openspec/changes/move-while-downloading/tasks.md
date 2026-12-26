# Tasks: Move to the Chosen Drive While Downloading

## 1. Storage

- [x] 1.1 `same_volume` and `allocated_size`. Verify: `cargo test -p dm-platform`.
- [x] 1.2 Second file for the disk writer: writes to both, copy, switch, and giving up after an error or a pause. Verify: `cargo test -p dm-storage`.
- [x] 1.3 Free space for the missing part only. Verify: `cargo test -p dm-storage`.
- [x] 1.4 Row and folder in one transaction. Verify: `cargo test -p dm-db`.

## 2. Daemon

- [x] 2.1 Follow the choice while the download runs, use a choice before the first byte, refuse a drive that is too small. Verify: `cargo test -p dm-daemon --test m73 moving`.
- [x] 2.2 Names of moves that run now count as taken. Verify: `cargo test -p dm-daemon --test m73`.

## 3. Interface

- [x] 3.1 List, details and progress window show the new folder and name at once. Verify: `npx vitest run src/lib/deck.test.ts` in `apps/desktop`.

## 4. Real program

- [ ] 4.1 Windows 11, two drives, slow local server, choice in the save window.
- [ ] 4.2 macOS and Linux by hand.
- [ ] 4.3 Review by the Architect.
