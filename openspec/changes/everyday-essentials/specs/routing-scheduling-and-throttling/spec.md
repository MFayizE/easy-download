## ADDED Requirements

### Requirement: Order of Waiting Downloads
The user SHALL be able to put a waiting download first, last, or before another one. The next free place MUST go to the first download in the line that may start. The order MUST stay after a restart. Each waiting row SHALL show its number.

#### Scenario: Download this first
- **WHEN** three downloads wait and the last one is put first
- **THEN** it starts as soon as a place is free

#### Scenario: Restart
- **WHEN** the daemon starts again
- **THEN** the waiting downloads have the same order as before
