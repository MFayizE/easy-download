## ADDED Requirements

### Requirement: The Extension Tells Its State in Words
The welcome page SHALL say that downloads go to Downdeck only when the connector answers, and otherwise list the steps that are missing. It MUST look again when the user comes back. Messages of the popup MUST be visible. Whenever the icon has a mark, its tooltip MUST say what the mark means.

#### Scenario: Connector is missing
- **WHEN** the extension is installed and the browser is not connected
- **THEN** the welcome page MUST show how to connect it, and MUST NOT say that downloads go to Downdeck

#### Scenario: Action fails
- **WHEN** an action in the popup fails
- **THEN** the popup MUST show it as text

### Requirement: Requested Downloads Start Downdeck
When the user sends a link from the context menu or from LinkGrabber and the daemon is offline, the extension SHALL send `start_daemon` and then the link one more time. This MUST work while automatic capture is off, and the limit of one automatic start per `60 s` MUST NOT apply.

#### Scenario: Right click after a restart of the computer
- **WHEN** nothing of Downdeck runs and the user sends a link from the context menu
- **THEN** the daemon MUST be started and take the link

#### Scenario: Daemon cannot start
- **WHEN** the start fails
- **THEN** the icon MUST show `!`
