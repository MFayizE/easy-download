## ADDED Requirements

### Requirement: Second File During a Move
The disk writer SHALL be the only owner of both files of a move. From the begin of the move until its end, every write MUST go to both files, and the older parts MUST be copied without holding back the transfer. It SHALL report the copy as whole only after the second file was written to the disk. Any error of the second file MUST end the move and MUST NOT affect the first file.

#### Scenario: Writes during the copy
- **WHEN** data arrives without a pause while the copy runs
- **THEN** the copy still ends, and the second file has the same bytes and the same BLAKE3 hash as the source

#### Scenario: Second drive disappears
- **WHEN** a write to the second file fails
- **THEN** the move ends with an error and the download goes on in the first file

### Requirement: Free Space for the Missing Part
Before a download goes on, the check of the free space SHALL count only what its partial file does not take on the volume yet.

#### Scenario: Drive nearly full because of the download itself
- **WHEN** half of a file is on the disk, and the free space is enough for the other half but not for the whole file
- **THEN** the download goes on
