# Proposal: Complete Torrents

> **Status:** in work since 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `04fb69b`.

## Why

The README promises magnet links and seeding "when you ask for it". A magnet link is always refused, because nothing can fetch the details of the torrent from other peers. The share ratio is stored, but no code can upload. The part that downloads also is weak: it opens a new connection for each piece, does not look at which pieces a peer has, and asks each tracker only once.

## What Changes

- **Magnet links work.** Downdeck finds peers through the trackers of the link, through the peers it knows and through the distributed table (DHT). It fetches the details from them, checks them against the link, and then downloads.
- **Peer connections stay open.** One connection carries many pieces. Several blocks are asked for at the same time, rare pieces come first, and trackers are asked again at their interval.
- **Sharing on request.** With a share ratio above zero, Downdeck uploads during the download and after it, until the ratio is reached. The file is `Completed` as soon as it is whole; the sharing goes on beside it, can be stopped, and goes on after a restart. Without a ratio, not one byte is uploaded, as before.
- **Speed limits count for torrents,** in both directions.
- **The proxy counts for torrents.** With a proxy, peers are reached only through it, and everything that needs UDP is off.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `bittorrent-and-webseed`: peer connections, magnet links, DHT, sharing.
- `daemon-ipc-and-cli`: a magnet link as input, the state while the details are fetched, the state of the sharing.

## Impact

- **For the Architect:** (1) The DHT client is our own small code (BEP 5, only questions), because `librqbit-dht` is refused by the policy on dependencies. (2) A UDP socket is open while a torrent without the private flag looks for peers. It takes no requests: Downdeck says that it is read-only (BEP 43).
- **No open TCP port.** Downdeck only opens connections to peers and shares over them. Peers behind a firewall that wait for an incoming connection cannot get anything from us.
- **Routes, crates:** unchanged.

## Non-Goals

- Incoming connections, UPnP, uTP, search for torrents in the local network (LSD), web interfaces of trackers.
- Torrents that have only the new format (v2). Hybrid torrents work through their v1 part.
