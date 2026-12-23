# high-density-download-ui Delta Specification

## ADDED Requirements

### Requirement: Recent Folders in the Add Dialog
The add dialog SHALL offer the five most recently used download folders, newest first and without duplicates. A folder that no longer exists or is not writable MUST NOT be offered. Choosing one MUST pass the same path checks as a typed folder.

#### Scenario: Recent folder chosen
- **WHEN** the user chooses a recent folder
- **THEN** the download is saved there

#### Scenario: Folder removed
- **WHEN** a recent folder has been deleted or its drive is not connected
- **THEN** it is not in the list

### Requirement: Custom Request Headers and curl Import
The add dialog SHALL let the user enter request headers or paste a `curl` command. Values of `Cookie`, `Authorization` and similar headers MUST be masked. Header values MUST NOT be saved in browser storage or shown again after the download has been added.

#### Scenario: Reserved header
- **WHEN** the user enters `Host`, `Range`, `Content-Length` or another reserved header
- **THEN** the dialog explains the refusal and nothing is added

#### Scenario: Header injection
- **WHEN** a header name or value contains a line break or NUL
- **THEN** it is refused

#### Scenario: Pasted command reviewed
- **WHEN** the user pastes a `curl` command
- **THEN** the dialog fills in the URL, file name and masked headers, and waits for confirmation

### Requirement: Slow-Download Explanation
The details view SHALL show the primary cause from the diagnostics endpoint in plain language with its measurements, and SHALL offer an action only when one applies. An unknown cause MUST be shown as unknown.

#### Scenario: User limit
- **WHEN** the cause is the user's own speed limit
- **THEN** the view shows the limit and a link to the setting

#### Scenario: Unknown cause
- **WHEN** the cause is unknown
- **THEN** the view says that there is not enough evidence, and suggests no action

### Requirement: Metered and Assembly Status
The list and details views SHALL distinguish an automatic metered pause from a manual pause, and SHALL show progress while a stream is being assembled. Both states MUST be available to screen readers.

#### Scenario: Metered pause
- **WHEN** a download is paused because of a metered connection
- **THEN** its status says so and offers "Resume anyway"

#### Scenario: Stream assembly
- **WHEN** all segments are complete and the file is being assembled
- **THEN** the status is "Finalizing" with a percentage
