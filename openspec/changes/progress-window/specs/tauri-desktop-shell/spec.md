## ADDED Requirements

### Requirement: Progress Window Without Focus and With Its Own Commands
The progress window SHALL open and come forward without taking the focus from the program that the user works in, and SHALL stay on a monitor that exists. Its capability file MUST grant exactly its own commands, the commands that act on one download by its id, and the two event permissions. Its own commands MUST NOT be granted to another window.

#### Scenario: No focus
- **WHEN** the window opens, grows or comes above the others because of a second download
- **THEN** the foreground window of the system stays the same

#### Scenario: Position
- **WHEN** the user has moved the window and a later download opens it again
- **THEN** it has the place where the user left it, or the lower right corner if that place is no longer on a monitor

#### Scenario: Capability gate
- **WHEN** the capability file of the window gets another permission, or another window gets one of its commands
- **THEN** `npm run security:tauri` fails
