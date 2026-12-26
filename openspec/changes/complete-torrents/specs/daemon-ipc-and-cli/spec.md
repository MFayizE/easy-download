## ADDED Requirements

### Requirement: Magnet Links and Sharing in the Daemon
`POST /v1/protocols/torrent` SHALL accept a `magnet:` link. The row MUST appear at once and MUST say that the details are fetched, until name and size are known. A pause and a restart MUST be possible at every moment. A torrent with a share ratio MUST become `Completed` when its files are whole; the sharing MUST go on beside it without a place in the queue, MUST be visible with its uploaded bytes, MUST be stoppable, and MUST go on after a restart of the daemon.

#### Scenario: Restart while the details are fetched
- **WHEN** the daemon stops before the details of a magnet link are known
- **THEN** the download goes on with the link after the next start

#### Scenario: Stop sharing
- **WHEN** the user stops the sharing of a completed torrent, with `resume` and `seed_ratio: 0` or with `pause`
- **THEN** the uploads end at once, and the row stays `Completed`

#### Scenario: Share later
- **WHEN** `resume` with a `seed_ratio` above zero comes for a completed torrent whose files are there
- **THEN** the files are checked and shared until the ratio is reached, counted over all runs

#### Scenario: Sharing has to wait
- **WHEN** all downloads are paused, the armed kill switch loses its interface, or the connection is metered and downloads pause on such connections
- **THEN** nothing is uploaded, and the sharing goes on by itself when the reason is gone

#### Scenario: Computer may sleep
- **WHEN** nothing but the sharing goes on
- **THEN** it does not keep the computer awake

#### Scenario: Same torrent twice
- **WHEN** a torrent is added that the list has already, or whose files are in the folder already
- **THEN** the answer is `409` with the reason, and no file changes

## MODIFIED Requirements

### Requirement: Non-HTTP Resume via Non-Secret Resume Descriptors
`POST /v1/downloads/{id}/resume` and `resume-all` MUST resume Metalink, torrent, SFTP, FTPS and FTP downloads through `start_protocol_job` using a persisted non-secret descriptor and vault credentials at resume time. Descriptors MUST never contain credentials, cookies or tokens and MUST be scrubbed on cancel, delete and completion. The descriptor of a torrent with its details MUST stay until its row is deleted or cancelled, because sharing and "Download again" need it.

#### Scenario: Paused non-HTTP download resumes
- **WHEN** a paused SFTP, FTPS, FTP, Metalink or torrent download is resumed
- **THEN** it re-enters the shared running registry and completes from its `.ddpart` or verified-piece offset

#### Scenario: Kill-switch pause is resumable
- **WHEN** a non-HTTP download is paused by the VPN kill-switch and the interface recovers
- **THEN** `resume` continues it

#### Scenario: Resume data holds no secret
- **WHEN** DB, WAL, SHM and the resume directory are scanned after resume
- **THEN** no vault sentinel or credential appears

#### Scenario: Corrupt descriptor fails cleanly
- **WHEN** a descriptor is missing or corrupted
- **THEN** the download becomes `Failed` with `INTERNAL_ERROR` and the daemon does not panic

#### Scenario: Complete torrent keeps its details
- **WHEN** a torrent is complete, and later its row is deleted
- **THEN** its details are there until the deletion, and are gone after it
