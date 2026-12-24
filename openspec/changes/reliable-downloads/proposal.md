# Proposal: Reliable Downloads

> **Status:** DRAFT for the Architect. The owner asked for an audit of the whole application and then for these fixes on 2026-12-24. Committed to `main` on 2026-12-25 before the review of the Architect. Baseline: commit `d0d29cf` with the open change `browser-capture-without-setup`.

## Why

The audit repeated seven faults with the real daemon. Two of them damage or keep files, five end a download that a user expects to finish:

1. Two unfinished downloads with the same name in one folder used one `.ddpart` file. Both ended as `Completed`, and both files were damaged.
2. "Delete file" left a complete file on the disk, because the application cancelled the download first and the daemon then no longer regarded the file as its own.
3. A network loss of 12 seconds ended a download as `Failed` for good.
4. After a restart of the daemon nothing continued. `Queued` downloads could not even be resumed together.
5. Links that refuse `HEAD` were reported as expired. Signed links often allow only `GET`.
6. Pause and resume failed on servers without range support.
7. A sign-in page was saved under the name of the file and shown as `Completed`.

## What Changes

- **One partial file per download.** A name that another unfinished download uses gets a number before the transfer starts, and a resumed download goes on in its own file.
- **Delete means delete.** A complete download cannot be cancelled. A file that cannot be deleted stays in the list, and the application says so.
- **Automatic new tries** after network failures, with growing waits. The download gives its place to others meanwhile.
- **Unfinished downloads go on** after a restart of the daemon. What the user paused stays paused.
- **`GET` after any refused `HEAD`**, except when the server asks for less traffic.
- **A new start instead of a failure** when the server never offered ranges.
- **A web page is not a file.** The download fails with a sentence that says what to do.

No route, no field and no error code is added. `POLICY_ROWS` stays at 72. No crate and no npm dependency is added, and the database schema does not change.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `coalesced-storage-and-integrity`: one partial file per download.
- `adaptive-segmentation`: resume without ranges, and new tries.
- `secure-http-transport`: the first request.
- `sqlite-persistence-and-recovery`: what goes on after a restart.
- `daemon-ipc-and-cli`: cancel and delete of a complete download, and web pages.
- `high-density-download-ui`: the state "Trying again" and the message after a failed delete.

## Impact

- **For the Architect:** `Interrupted Downloads Go On` changes what a restart does. Until now a restart left everything `Paused`. The scenario "Restart does not resurrect paused items" still holds.
- **ADRs affected but unchanged:** ADR-002 (network transport), ADR-003 (disk writes and hashing), ADR-004 (IPC), ADR-007 (persistence).
- **SLOs** (`docs/architecture/01_PRODUCT_SCOPE_AND_SLOS.md`): unchanged.

## Non-Goals

- A setting for the number of tries.
- Cookies, headers and the proxy of a download after a restart. They are secrets and never reach the disk, so such a download asks for a new link.
- Torrent, Metalink, FTP and SFTP downloads do not try again by themselves yet.
