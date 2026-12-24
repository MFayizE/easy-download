## ADDED Requirements

### Requirement: Moving a File Through Relink
`POST /v1/downloads/{id}/relink` SHALL accept `move_file`. The daemon then moves the file itself: a complete one at once, an unfinished one directly after its row is `Completed`. It MUST NOT interrupt the transfer, MUST NOT overwrite a file, MUST keep the origin mark of the operating system, and MUST store a wish for an unfinished download so that it survives a restart. Remote callers MUST be refused. No route is added.

#### Scenario: Wish during the transfer
- **WHEN** `relink` with `move_file` names another folder while the download runs over a link that works only once
- **THEN** the server receives no further request, and the complete file, `final_path`, `dest_dir` and `filename` have the new place

#### Scenario: Name is taken
- **WHEN** a file with the wanted name exists
- **THEN** it stays unchanged and the moved file gets a number

#### Scenario: Target is on another volume
- **WHEN** a rename is not possible
- **THEN** the file is copied under a temporary name, renamed after the copy is complete and written to disk, and only then is the first copy removed

#### Scenario: Target cannot be used
- **WHEN** the wanted folder cannot be created or written at the end of the transfer
- **THEN** the download is still `Completed` and the file stays in its first folder

#### Scenario: Relative path or remote caller
- **WHEN** `new_path` is relative, or the request arrives through the remote listener
- **THEN** the daemon answers with an error and moves nothing

### Requirement: Received Bytes of a Running Download
`GET /v1/downloads/{id}` SHALL count the bytes received so far for a running download, also before the first block is stored.

#### Scenario: Slow server
- **WHEN** a server sends less than one block in the first seconds
- **THEN** `downloaded_bytes` is above zero as soon as data has arrived, and never above `total_bytes`
