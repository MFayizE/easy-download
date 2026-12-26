# Tasks: Complete Torrents

## 1. Engine (`dm-protocols`)

- [x] 1.1 `wire` and `session`: lasting connections, extended handshake, blocks in flight, limits. Verify: `cargo test -p dm-protocols torrent`.
- [x] 1.2 `picker`: rarest first, unfinished first, last blocks from several peers, wrong pieces. Verify: `cargo test -p dm-protocols picker`.
- [x] 1.3 `discovery`: trackers again at their interval, PEX, waiting for peers. Verify: `cargo test -p dm-protocols --test torrent_swarm`.
- [x] 1.4 `dht`: search against local nodes. Verify: `cargo test -p dm-protocols dht`.
- [x] 1.5 `magnet`: details from local peers, wrong and too large ones refused. Verify: `cargo test -p dm-protocols --test torrent_swarm magnet`.
- [x] 1.6 Sharing during and after the download, the ratio, no byte without a ratio. Verify: `cargo test -p dm-protocols --test torrent_swarm sharing`.
- [x] 1.7 Speed limit and proxy. Verify: `cargo test -p dm-protocols --test torrent_swarm`.

## 2. Daemon

- [x] 2.1 A magnet link is accepted, shows that it fetches the details, survives a pause and a restart. Verify: `cargo test -p dm-daemon magnet`.
- [x] 2.2 Sharing after `Completed`: progress, stop, restart. Verify: `cargo test -p dm-daemon sharing`.

## 3. Interface

- [x] 3.1 Magnet links in the window for new downloads, choice of the share ratio, state and stop of the sharing. Verify: `npx vitest run` in `apps/desktop`.

## 4. Real program

- [x] 4.1 A public torrent of a Linux distribution from its magnet link, with the real daemon.
- [ ] 4.2 Review by the Architect.
