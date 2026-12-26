## ADDED Requirements

### Requirement: Permission for Plain FTP per Download
A `ftp://` address MUST be refused unless the request says `allow_plaintext_ftp`. With it, the daemon SHALL load the file over an unencrypted connection, and SHALL keep the permission with this download only, also for a pause and a restart. The application MUST say before that name, password and file are not encrypted. A remote caller MUST NOT be able to give the permission through a browser message.

#### Scenario: Allowed
- **WHEN** `downdeck add --allow-plaintext-ftp ftp://server/file` runs
- **THEN** the file is loaded

#### Scenario: Not allowed
- **WHEN** the same address is added without the permission
- **THEN** it is refused, and the message says how to allow it
