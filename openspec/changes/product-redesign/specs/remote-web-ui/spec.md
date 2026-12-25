## MODIFIED Requirements

### Requirement: Phone and Tablet Layout
Below `720 px` the Web UI SHALL show its views in a horizontal strip, each download in two lines and the details as a sheet from below, and MUST keep every queue action reachable. Touch targets there MUST be at least `36 px` high.

#### Scenario: Filter on a phone
- **WHEN** the UI is `390 px` wide
- **THEN** every filter can be reached, and the page itself does not scroll sideways

#### Scenario: Settings on a phone
- **WHEN** the UI is `390 px` wide
- **THEN** "Settings", the theme and "Sign out" are in one menu

## ADDED Requirements

### Requirement: Live Counts
The numbers beside the views SHALL follow each change of a state at once and without a request.

#### Scenario: Download paused on another device
- **WHEN** an event says that a running download was paused
- **THEN** "Downloading" and "Paused" change, and no request is sent

### Requirement: Read-Only Sign-In Is Visible
A page that was opened with a key that may only read SHALL say so and MUST NOT show a command that the server would refuse.

#### Scenario: Read-only key
- **WHEN** the user signs in with such a key
- **THEN** the page says "view only", and "Add", "Pause all" and "Remove" are not there
