## ADDED Requirements

### Requirement: Extraction Chosen for One Archive
The user SHALL be able to choose for one archive whether it is extracted, in the save window, in "Add download", in the list and in the details, also while it still loads. This choice MUST stand above the setting for all archives. These controls MUST be there only for files that Downdeck can extract.

#### Scenario: Chosen while it loads
- **WHEN** the user chooses "Extract" in the save window of a ZIP file and the setting for all archives is off
- **THEN** the archive is extracted when it is complete

#### Scenario: Not this one
- **WHEN** the setting for all archives is on and the user switches it off for one download
- **THEN** this archive is not extracted

#### Scenario: Archive in several parts
- **WHEN** the user extracts any part of a set whose other parts are not complete
- **THEN** the application says which part is missing, or extracts the set when the last part is there

### Requirement: Folder for Each Archive
Extraction SHALL put the files into a new folder beside the archive, with the name of the archive. It MUST NOT write into a folder that exists.

#### Scenario: Folder exists
- **WHEN** `photos.zip` is extracted and `photos` exists
- **THEN** the files are in `photos (1)`

### Requirement: Password for One Archive
The user SHALL be able to give a password with the choice, and again when it is missing or wrong. This password MUST NOT be written to the database, to a log or to an event, and MUST NOT be shown again. Without one, the saved passwords of the vault SHALL be tried.

#### Scenario: Password missing
- **WHEN** an archive with a password is complete and neither the user nor the vault has it
- **THEN** the row says that a password is needed and has a button to enter it, and no file is left behind

#### Scenario: Restart before the end
- **WHEN** Downdeck starts again before the archive is complete
- **THEN** the archive is still extracted when it is complete, and the user is asked for the password then
