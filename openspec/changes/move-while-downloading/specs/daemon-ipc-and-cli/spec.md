## ADDED Requirements

### Requirement: Running Download Moves to Another Volume at Once
When `relink` with `move_file` names a folder on another volume for a running HTTP download, the daemon SHALL take the partial file there while the transfer goes on. It MUST keep the open connections, MUST NOT request data again that it already has, and MUST delete the first partial file after the switch. On the same volume, and for downloads that are not plain HTTP files, the file is moved after it is complete.

#### Scenario: Another drive during the transfer
- **WHEN** the user chooses a folder on another volume while the download runs over a link that works only once
- **THEN** the partial file of the first folder disappears before the download is complete, `dest_dir` and `filename` show the new place, and the complete file has the right content

#### Scenario: Choice before the first byte
- **WHEN** the place is chosen before the server has answered
- **THEN** the first folder never holds a partial file

#### Scenario: Not enough space
- **WHEN** the whole file does not fit on the chosen volume
- **THEN** `relink` answers with an error that names the needed and the free space, and the download goes on unchanged

#### Scenario: Pause in the middle of the copy
- **WHEN** the download is paused before the copy is whole
- **THEN** the first partial file has everything, the second one is deleted, and the download can go on

#### Scenario: Name is taken
- **WHEN** a file or a partial file of another download has the wanted name
- **THEN** it stays unchanged, the moved file gets a number at once, and that name does not change again after the download is `Completed`

#### Scenario: The move does not work
- **WHEN** the chosen volume fails before the switch
- **THEN** the transfer goes on in the first folder, and the file is moved after it is complete
