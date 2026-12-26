## ADDED Requirements

### Requirement: Progress Window for New Downloads
The desktop application SHALL show new downloads in one small window (`progress.html`) that opens by itself when a download starts while the main window is not the foreground window. The window MUST be on by default, MUST be switchable in Settings and in the window itself, MUST NOT open in silent mode, and MUST NOT stop a download when it is closed. It SHALL show name, state, percent, speed, time left, the part of the file that each connection has loaded, and the actions that fit the state.

#### Scenario: Download from the browser
- **WHEN** a download from the browser is running and the window that asks where to save has been answered or closed
- **THEN** the progress window opens with this download

#### Scenario: The user works in the main window
- **WHEN** a download starts while the main window is the foreground window
- **THEN** no progress window opens

#### Scenario: Several downloads
- **WHEN** a second download starts while the progress window is open
- **THEN** the same window shows both, one of them open and the other as one line

#### Scenario: Closed by the user
- **WHEN** the user closes the window while a download is running
- **THEN** the download goes on, and the window does not open again for this download

#### Scenario: Close when done
- **WHEN** "Close when done" is on and the last download of the window is complete, with its checks and its extraction
- **THEN** the window closes, unless a check stopped the file or the archive needs a password

#### Scenario: Server without ranges
- **WHEN** the server cannot continue a download
- **THEN** the window says before the pause that the download starts again from 0

#### Scenario: Switched off
- **WHEN** the user presses "Do not show again"
- **THEN** no download opens the window any more, the window offers "Undo", and the switch in Settings is off
