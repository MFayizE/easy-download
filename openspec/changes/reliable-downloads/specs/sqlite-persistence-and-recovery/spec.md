## ADDED Requirements

### Requirement: Interrupted Downloads Go On
After a start, the daemon SHALL put every download back in the line that a shutdown or a crash interrupted, and SHALL start all `Queued` downloads in the order in which they were added. Downloads that the user, a metered connection or a hand-off paused MUST stay `Paused`. While the VPN kill switch is active and the VPN is not connected, none of them MUST start. A name that the user chose MUST survive the restart.

#### Scenario: Restart with one paused, one running and one waiting download
- **WHEN** the daemon stops with one download in each of these states and starts again
- **THEN** the running and the waiting one complete, the waiting one under its chosen name, and the paused one stays `Paused`

#### Scenario: Repeated crashes
- **WHEN** the daemon is killed several times during a transfer
- **THEN** the download goes on by itself after each start and the file is equal to the original
