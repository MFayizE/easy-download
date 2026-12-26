## ADDED Requirements

### Requirement: Computer Stays Awake While Downloading
While at least one download runs and `keep_awake` is on, the daemon SHALL keep the system from going to sleep by itself. It MUST NOT keep the screen on, and MUST give the request back when nothing runs, when the setting is switched off, and when the daemon ends in any way.

#### Scenario: Last download ends
- **WHEN** the last running download is complete
- **THEN** the system may sleep again

### Requirement: Log File
The daemon SHALL write its messages to a file in the log folder of the platform. The files together MUST stay below 6 MB. No password, token, cookie, query of an address or login in an address may be in them.

#### Scenario: Address with a token
- **WHEN** a download of `https://user:secret@host/file?token=abc` fails
- **THEN** the log names the host and the path, but neither `secret` nor `abc`
