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

- [x] 4.1 Windows 11, real daemon, two real drives, slow local server: the file left the first drive 0.1 s after the choice, over the same connections, and the complete file has the right bytes. A drive without enough space was refused.
- [x] 4.2 The same through the save window of the real program: 7 checks, all right. The file moved 47 ms after "Save".
- [ ] 4.3 macOS and Linux by hand.
- [ ] 4.4 Review by the Architect.
