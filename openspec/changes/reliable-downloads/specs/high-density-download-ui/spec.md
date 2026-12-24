## ADDED Requirements

### Requirement: Waiting for a New Try and Failed Deletes Are Visible
A `Queued` download with an error code SHALL be shown as "Trying again", and its details SHALL show the reason and the wait. "Delete file" MUST NOT cancel the download first. When a file could not be deleted, the application MUST say so and keep the row.

#### Scenario: File in use
- **WHEN** the user deletes two files and another program uses one of them
- **THEN** one row disappears, the other stays, and a message says that one file was not deleted
