## MODIFIED Requirements

### Requirement: Resume Remote-Identity Validation and Clean Restart Recovery
On resuming a paused download whose server offered ranges, the engine SHALL validate `ETag`, `Last-Modified`, and `Content-Length` (and require `206 Partial Content` on ranged resumes). If the remote resource changed, the engine MUST transition to `Failed(RemoteFileChanged)` without corrupting `.ddpart`, and SHALL restart cleanly from byte `0` when resumed with `restart_from_zero: true` (`downdeck resume --restart`).

#### Scenario: Remote ETag or Content-Length change halts resume safely and supports clean restart
- **WHEN** a paused download resumes against a server whose `ETag` or `Content-Length` changed (or that replies `200 OK` instead of `206`)
- **THEN** the engine MUST transition to `Failed(RemoteFileChanged)` without overwriting `.ddpart`, and calling `POST /v1/downloads/{id}/resume` with `restart_from_zero: true` (`downdeck resume --restart`) SHALL truncate and restart cleanly from byte `0`

## ADDED Requirements

### Requirement: Resume Without Ranges
A download whose server never offered ranges cannot be continued. On resume the engine SHALL start it again from byte `0` without asking.

#### Scenario: Server without ranges
- **WHEN** a download from a server that never offered ranges is paused and resumed
- **THEN** it starts again from byte `0` under the same name and completes

### Requirement: New Tries After Network Failures
After a failed name lookup, a lost or refused connection, a timeout, or the status `408`, `429`, `500`, `502`, `503` or `504`, an HTTP download SHALL become `Queued` with an error code and a sentence that names the wait, and SHALL try again by itself. It MUST NOT hold a place meanwhile. Pause, cancel and delete MUST end the tries, and resume MUST try at once.

#### Scenario: The network comes back
- **WHEN** the network is gone for longer than one try, both for a download with ranges and for one without
- **THEN** both complete without an action of the user, and both files are equal to their originals

#### Scenario: Pause during the wait
- **WHEN** the user pauses a download that waits for its next try and the network comes back
- **THEN** it stays `Paused`

### Requirement: Waits and Number of Tries
The waits between tries MUST grow from `2 s` to `5 min`, MUST NOT be shorter than the server asked for, and MUST start again from `2 s` after progress. The download SHALL become `Failed` after `54` tries without progress, after `5` when the server has never answered, and after `5` transfers that each start from byte `0`.

#### Scenario: Address that never answers
- **WHEN** a link names a server that does not exist
- **THEN** the download is `Failed` after `5` tries and not after hours
