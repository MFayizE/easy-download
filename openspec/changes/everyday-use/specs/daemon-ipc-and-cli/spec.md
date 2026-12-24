## ADDED Requirements

### Requirement: Default Folder for New Files
Without `--dest-dir` and without a folder chosen in the settings, an installed daemon SHALL save to the "Downloads" folder that the system reports for the user. Portable mode, a missing folder, and `--listen-remote` without `--dest-dir` SHALL use `downloads` inside the data folder. A saved setting that names this old default MUST count as not chosen.

#### Scenario: Update of an installation
- **WHEN** a daemon starts whose saved folder is the old default inside the data folder
- **THEN** new downloads MUST go to the "Downloads" folder, and existing downloads MUST keep their folder

#### Scenario: Remote listener keeps its folder
- **WHEN** the daemon starts with `--listen-remote` and without `--dest-dir`
- **THEN** the folder of the user MUST NOT become the default or the root for remote callers

### Requirement: List Rows Say What Happened
`DownloadSummary` SHALL carry the optional field `error_message` with a sentence for the user. Technical parts MUST follow after `Details:`. Reading the list SHALL report a complete download whose file is gone as `Missing`, and MUST wait at most `300 ms` for the file system. A resumed download without a free place MUST be `Queued` at once.

#### Scenario: File that the server does not have
- **WHEN** a server answers `404`
- **THEN** the row MUST say that the server does not have this file

#### Scenario: Moved file
- **WHEN** the file of a complete download is moved away and later moved back
- **THEN** the next reading of the list MUST report `Missing`, and the one after the return `Present`

#### Scenario: Resume with all places taken
- **WHEN** a paused download is resumed while the maximum number of downloads runs
- **THEN** its state MUST be `Queued` until it starts
