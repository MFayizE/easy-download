## ADDED Requirements

### Requirement: Named Queues
The user SHALL be able to make queues with a name, a number of downloads at the same time, an optional speed limit and optional hours, and to move downloads between them, also while they run. The daemon MUST enforce them without a window. A download without a named queue SHALL be in the main queue.

#### Scenario: Hours of a queue end
- **WHEN** the hours of a queue end while one of its downloads runs
- **THEN** the download stops, waits as "Queued", and goes on from where it was when the hours begin again

#### Scenario: Two limits
- **WHEN** a queue has a limit of 2 MB/s and the limit for everything is 5 MB/s
- **THEN** the downloads of the queue have 2 MB/s together

#### Scenario: Queue removed
- **WHEN** the user removes a queue
- **THEN** its downloads are in the main queue

#### Scenario: Moved again while it stops
- **WHEN** a running download is moved to a queue and, before its run has ended, to another one that is closed
- **THEN** it waits as "Queued" there and does not run

### Requirement: Watch Folder
The user SHALL be able to name one folder whose lists of links (`.txt`), torrent and metalink files are added as downloads. A file MUST be read only when it has not changed for `3 s`, and MUST move to `processed` afterwards. What could not be added MUST be in `failed`, with the reason. Only a caller on this computer MUST be able to set the folder.

#### Scenario: Folder for downloads
- **WHEN** the user chooses the folder for downloads or the overflow folder
- **THEN** it is refused, because a website could start downloads with it

#### Scenario: Link that cannot be added
- **WHEN** one of ten links in a list is refused
- **THEN** nine downloads start, and the tenth link is in `failed` with the reason
