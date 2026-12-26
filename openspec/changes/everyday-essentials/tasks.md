# Tasks: Everyday Essentials

## 1. Daemon and network

- [x] 1.1 Stay awake. Verify: `cargo test -p dm-platform awake`, on Windows `powercfg /requests`.
- [x] 1.2 Log file. Verify: `cargo test -p dm-daemon log`.
- [x] 1.3 Order of the line. Verify: `cargo test -p dm-daemon --test m73 line`.
- [x] 1.4 Logins of sites, Basic and Digest. Verify: `cargo test -p dm-net login`, `cargo test -p dm-daemon login`.
- [x] 1.5 Proxy for everything. Verify: `cargo test -p dm-net proxy`, `cargo test -p dm-daemon proxy`.
- [x] 1.6 Recycle bin. Verify: `cargo test -p dm-platform trash`.

## 2. Application

- [x] 2.1 Video pages in the window for new downloads.
- [x] 2.2 Own network, sign in, order, proxy, awake, log folder.
- [x] 2.3 Note about new versions. Verify: `cargo test --lib updater` in `apps/desktop/src-tauri`.
- [x] 2.4 Download again, recycle bin.
- [x] 2.5 Size, contrast, keyboard. Verify: `npx vitest run`, `node scripts/check-bundle-size.mjs`, the smoke tests in `apps/desktop`.

## 3. Extension

- [x] 3.1 Alt and click. Verify: `npm test` in `apps/extension`.

## 4. Real program

- [ ] 4.1 Windows 11: each item once by hand in the real program.
- [x] 4.2 README and pictures.
- [ ] 4.3 macOS and Linux by hand.
- [ ] 4.4 Review by the Architect.
