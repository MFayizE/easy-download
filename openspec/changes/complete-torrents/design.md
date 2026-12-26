# Design: Complete Torrents

## Parts

| Module in `dm-protocols/src/torrent/` | Task |
| :--- | :--- |
| `wire` | One connection to one peer: handshake (BEP 3, BEP 10), messages, limits for every length, dialling through the bound network or the proxy |
| `session` | The life of a connection: bitfield, choking, blocks in flight, `ut_metadata`, `ut_pex`, uploads |
| `picker` | Which piece comes next: rarest first, unfinished pieces before new ones, the last blocks from several peers |
| `discovery` | Where peers come from: trackers again and again, PEX, DHT, the list of the user |
| `dht` | Questions to the distributed table: `get_peers` in rounds, nothing else |
| `magnet` | From a link to a checked `info` dictionary |
| `engine` | Joins them with web seeds, layout, progress and errors |

The engine is one task that owns all decisions. Each connection is a task that talks to it over channels with a limit. A piece is written only after its hash is right, as before.

## Limits

At most 50 connections, 5 attempts to connect at the same time per second, 500 known addresses, 64 MiB of pieces in memory. A peer that sends a wrong piece loses the connection and does not come back. When several peers gave blocks of a wrong piece, the piece is asked for again from one peer alone, so the wrong one is found.

## When there is nobody

A torrent without reachable peers waits and looks again, as every torrent program does. It shows that it looks for peers. It fails only when nothing can help: no tracker, no DHT allowed, no web seed left. A magnet link gets the same patience for its details.

## Magnet

The row appears at once, with the name from the link or the hash. `ut_metadata` gives the `info` dictionary in blocks of 16 KiB, at most 16 MiB, from several peers in turn. Its SHA-1 must be the one of the link. Then the result is stored like the content of a `.torrent` file, so that a resume does not need the peers again. The private flag inside turns PEX and DHT off from that moment on.

## Sharing

- Ratio zero: we never unchoke anybody and never send a block.
- Ratio above zero: at most 4 peers get data at the same time, chosen every 10 s by what they gave us, and one by chance every 30 s. Blocks are read from the staged pieces or from the finished files.
- After the download, the daemon marks the row as `Completed` and starts the sharing as its own task. It takes no place in the queue. It ends at `uploaded >= ratio * size`, when the user stops it, or when the files are gone or changed.
- Pieces whose bytes were only in the pad file (a neighbour that was not selected) are not offered.

## DHT

Start nodes are the known public ones and the `nodes` of the torrent. A search asks the closest nodes for `get_peers` in rounds of 8, with at most 200 questions and 2 s for an answer. It is repeated every 5 minutes while peers are wanted. All answers are checked in length and numbers. Addresses in private networks are refused, unless peers in the own network are allowed. DHT is off for private torrents, with a proxy, with an armed kill switch, and when the user switched it off.

## Rejected

- **`librqbit` as a whole.** It brings `reqwest` and other crates that the policy forbids.
- **Upload during the download by default.** It would make downloads faster in some swarms, but the README promises that nothing is shared unless the user asks.
