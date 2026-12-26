## ADDED Requirements

### Requirement: Speed Limit of One Download
A download SHALL be able to have its own speed limit, beside the limits of its queue and of all downloads. The lowest one counts. It MUST be possible to set, change and remove it while the download runs, without new connections, and it MUST stay after a restart of the daemon.

#### Scenario: Limit from the command line
- **WHEN** `downdeck add --max-bps 1M <address>` loads a file from a fast server
- **THEN** the download runs at about 1 MB/s, and others are not slowed down

#### Scenario: Change during the transfer
- **WHEN** the limit is removed while the download runs
- **THEN** it gets faster over the same connections
