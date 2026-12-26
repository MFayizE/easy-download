## ADDED Requirements

### Requirement: Place of a Partial File Changes in One Transaction
The store SHALL change folder, name, partial path and final path of a download, and the setting with its folder, in one transaction.

#### Scenario: Crash around the switch
- **WHEN** the daemon ends at any moment of a move
- **THEN** the row names a partial file that has every byte of the stored progress
