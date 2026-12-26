## ADDED Requirements

### Requirement: Deleted Files Go to the Recycle Bin
When the user deletes a finished file in the application, the daemon SHALL move it to the recycle bin of the system. A torrent with a folder of its own MUST go there with all its files. When the drive has no recycle bin, the file MUST NOT be deleted without a question that says so.

#### Scenario: Delete and get back
- **WHEN** a finished file is deleted in the application
- **THEN** it is in the recycle bin and can be restored to its old place

#### Scenario: Drive without a recycle bin
- **WHEN** the file is on a network drive without one
- **THEN** it stays until the user confirms that it is deleted for good
