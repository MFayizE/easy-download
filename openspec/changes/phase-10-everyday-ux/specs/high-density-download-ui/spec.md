## ADDED Requirements

### Requirement: Speed Limit Within Reach
The bar at the bottom SHALL show the limit that applies and who set it, and SHALL let the user choose another one or none in two clicks.

#### Scenario: Limit from the schedule
- **WHEN** the weekly schedule limits the speed
- **THEN** the bar says that the limit comes from the schedule

### Requirement: Reasons With a Next Step
The details of a download that failed or needs help SHALL say in plain words what happened, and SHALL offer the step that helps when there is one.

#### Scenario: Link that has expired
- **WHEN** a download fails with HTTP 403 or 410
- **THEN** the details offer "New link"

#### Scenario: Full drive
- **WHEN** a download fails because the drive is full
- **THEN** the details say so, and no step promises to repair it by itself

### Requirement: Backup Without Secrets
The settings SHALL write the routing rules, the weekly schedule, the sound and the appearance to a file, and read them again. The file MUST NOT contain passwords, tokens or addresses of webhooks. A rule whose name exists already MUST stay as it is, and the application SHALL say how many rules it added, kept and refused.

#### Scenario: Damaged file
- **WHEN** the file is not a backup of Downdeck
- **THEN** nothing MUST change, and the application MUST say so

### Requirement: Sound at the End
The application SHALL be able to play a short sound when a download is complete. It MUST be off after installation and silent in the quiet hours.

#### Scenario: Night
- **WHEN** a download ends in the quiet hours
- **THEN** no sound MUST be played

### Requirement: Free Space in View
The window SHALL show the free space of the drive that takes new downloads, and SHALL mark it when it is low. The web view MUST NOT send a path for this.

#### Scenario: Little space
- **WHEN** less than 5 GiB are free
- **THEN** the number has a warning icon and not only another colour

### Requirement: QR Code of a Saved Computer
The settings SHALL show the address of a saved computer as a QR code that is made in the application. It MUST NOT contain the key.

#### Scenario: Address that is too long
- **WHEN** the address does not fit in the code
- **THEN** no code is shown and the address stays readable as text
