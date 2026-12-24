## ADDED Requirements

### Requirement: One Partial File per Download
Two unfinished downloads MUST NOT write to the same `.ddpart` file. When another unfinished download uses the partial file of a name, the daemon SHALL choose `name (n).ext` before the transfer starts and SHALL store the choice before it creates the file. Names that differ only in upper and lower case count as the same. A direct FTP or SFTP download with a used name MUST be refused with `409`.

#### Scenario: Two files with one name
- **WHEN** two downloads of different files named `setup.exe` run at the same time in one folder, and one of them is paused and resumed
- **THEN** both files are complete and equal to their originals, as `setup.exe` and `setup (1).exe`

### Requirement: Own File on Resume and No Leftovers
A resumed download MUST go on in its own file, folder and category. Before a new transfer, a partial file that no download uses MUST be removed.

#### Scenario: Leftover of a removed download
- **WHEN** a longer `file.bin.ddpart` of a removed download exists and a file named `file.bin` of unknown length is downloaded
- **THEN** the finished file contains no byte of the leftover
