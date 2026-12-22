# routing-scheduling-and-throttling Delta Specification

## ADDED Requirements

### Requirement: Overflow Folder
The user MAY configure one overflow folder. When a new download of known size will not fit on its destination volume, the daemon SHALL use the overflow folder if the download fits there, and MUST tell the user. The choice MUST be made before data is written and MUST NOT change during a download. The folder MUST pass the same path checks as any other destination.

#### Scenario: Main volume too small
- **WHEN** a `20 GB` download is added, the main volume has `5 GB` free and the overflow volume has `100 GB` free
- **THEN** the file is saved in the overflow folder, and the change is shown in the list and events

#### Scenario: Neither volume fits
- **WHEN** neither volume has enough space
- **THEN** the download is refused with the sizes, and nothing is written

#### Scenario: Unknown size
- **WHEN** the server does not report a size
- **THEN** the normal destination is used

#### Scenario: Overflow folder unavailable
- **WHEN** the overflow drive is not connected
- **THEN** it is ignored, and the daemon does not create the folder at that path
