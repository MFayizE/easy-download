# Proposal: Move to the Chosen Drive While Downloading

> **Status:** built on 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `f2f7026`.

## Why

A download from the browser starts at once, in the default folder, while the save window still asks where the file shall go. When the user chose a folder on another drive, the whole file was first written to the default drive and copied when it was complete. A file of 10 GB needed 10 GB of space on both drives for some time, and the copy at the end took minutes. The daemon already wrote directly to the right folder in every other case.

## What Changes

- **A web download goes to the chosen drive at once.** The part that is already there, usually a few MB, is copied while the download goes on. New data goes to both files until the copy is whole, and then only to the chosen drive. The connections stay open, so a link that works only once survives.
- **A choice before the first byte** is used from the start, without any copy.
- **A drive without enough space is refused in the save window,** with the needed and the free space, not at the end of the download.
- **A crash, a pause or a full drive in the middle** leaves the first file whole. The file is then moved when it is complete, as before.
- **Fix:** a download that goes on needs free space only for its missing part. Before, the whole size was asked for again, so a large download could not go on when the drive was nearly full because of its own first part.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `daemon-ipc-and-cli`: `relink` with `move_file` for a running download.
- `coalesced-storage-and-integrity`: a second file for the disk writer, and the check of the free space.
- `sqlite-persistence-and-recovery`: the place of a partial file changes in one transaction.

## Impact

- **For the Architect:** (1) the disk writer has two new commands, `BeginMove` and `EndMove`. It still is the only owner of the files. (2) `StateChanged` is sent with the same state twice (`Running`, `Running`) after a move, so that the windows read the row again. (3) `dm-platform` has two new calls with `unsafe` on Windows, `same_volume` and `allocated_size`.
- **Size of the container image:** the image for `arm64` had 23 KB left under its limit of 49,000,000 B. `regex-automata` and `aho-corasick`, which only the routing rules use, are now built for size. The limit stays.
- **Protocol, routes, extension, crates, npm dependencies:** unchanged.

## Non-Goals

- Streams, torrents and videos through `yt-dlp` still move when they are complete. They have several files or write them with another program.
- On the same volume nothing changes: a rename at the end costs nothing.
- When the default drive has no space at all, the download fails before the save window opens, and the browser keeps it.
