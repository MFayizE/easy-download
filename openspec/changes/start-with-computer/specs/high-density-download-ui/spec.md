## ADDED Requirements

### Requirement: Switch for the Start with the Computer
Settings, General SHALL have the switch "Start with the computer", and the start screen the same as a box that is visible without scrolling. It MUST be off until the user turns it on, and MUST show what the system says. When the system refuses the change, the reason MUST be shown and the switch MUST keep its state.

#### Scenario: New user
- **WHEN** the start screen opens for the first time
- **THEN** the box is there and off

#### Scenario: Portable version
- **WHEN** Downdeck runs in portable mode
- **THEN** the switch in Settings cannot be used and says why, and the start screen has no box
