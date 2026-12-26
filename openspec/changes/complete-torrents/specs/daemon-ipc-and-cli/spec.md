## ADDED Requirements

### Requirement: Magnet Links and Sharing in the Daemon
`POST /v1/protocols/torrent` SHALL accept a `magnet:` link. The row MUST appear at once and MUST say that the details are fetched, until name and size are known. A pause and a restart MUST be possible at every moment. A torrent with a share ratio MUST become `Completed` when its files are whole; the sharing MUST go on beside it without a place in the queue, MUST be visible with its uploaded bytes, MUST be stoppable, and MUST go on after a restart of the daemon.

#### Scenario: Restart while the details are fetched
- **WHEN** the daemon stops before the details of a magnet link are known
- **THEN** the download goes on with the link after the next start

#### Scenario: Stop sharing
- **WHEN** the user stops the sharing of a completed torrent
- **THEN** the uploads end at once, and the row stays `Completed`
