## ADDED Requirements

### Requirement: Entry for the Start with the Computer
The desktop application SHALL be able to add itself to the programs that the system starts when the user signs in, for this user only and with `--background`. The state MUST be read from the system each time and MUST NOT be stored by Downdeck. Portable mode MUST NOT create an entry.

#### Scenario: Turned on
- **WHEN** the user turns the switch on and signs in again
- **THEN** Downdeck runs with its icon in the tray and without a window

#### Scenario: Turned off in the Task Manager
- **WHEN** the user turns the entry off in the Task Manager of Windows
- **THEN** the switch in Downdeck is off, and turning it on there works

#### Scenario: Program at another place after an update
- **WHEN** the entry is on and names an older place of the program
- **THEN** the next start of Downdeck corrects it

#### Scenario: Portable mode
- **WHEN** Downdeck runs in portable mode
- **THEN** both commands leave the system unchanged
