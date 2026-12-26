## ADDED Requirements

### Requirement: Save Window for Browser Downloads
The desktop application SHALL ask in a window of its own (`save`) where to save a download that came from the browser, while the transfer already runs. The window MUST be destroyed afterwards, MUST have the navigation guards of every other window, and MUST be granted only the two event permissions and its own four commands, which no other window MAY have. The web view MUST NOT send a path: it names a folder that Rust has shown to it.

#### Scenario: Name and folder are chosen while the file loads
- **WHEN** a download with a `browser:*` tag receives data and the user confirms another name and folder
- **THEN** the transfer continues without a new request, and the complete file is found only under the chosen name in the chosen folder

#### Scenario: Video from the button on videos
- **WHEN** the user chooses a quality of a page video, which `yt-dlp` loads
- **THEN** the window opens at once with the title of the video as the name, and the complete file has the chosen name and folder, with the ending of its real type
- **AND** no window opens for a whole playlist, whose files have no single name

#### Scenario: Window is closed without an answer
- **WHEN** the user closes the window with its close button, presses Escape or chooses "Cancel download"
- **THEN** the download is cancelled, the part already loaded is deleted and no row of it stays in the list
- **AND** a file that was complete already goes to the recycle bin

#### Scenario: Application ends while the window is open
- **WHEN** the application ends without an answer in the window
- **THEN** the download continues and keeps the name and folder it already had

#### Scenario: Hand-off is taken back
- **WHEN** the browser keeps a download and its job is cancelled
- **THEN** no window stays open for it

#### Scenario: Other downloads are not asked about
- **WHEN** a download was added in the application, on the command line or before the application was started, or an old browser download is resumed
- **THEN** no window opens

#### Scenario: A name cannot leave the folder
- **WHEN** the window sends a name with a path separator, a drive prefix, only dots or a control character
- **THEN** the command fails, the file is not moved and the window shows the reason

#### Scenario: Widened capability is refused
- **WHEN** `capabilities/save.json` gets another permission or window, or another capability file gets one of the four commands
- **THEN** `scripts/check-tauri-security.mjs` exits non-zero

### Requirement: Quiet Start for the Browser
With the argument `--background` the application SHALL start in the tray without its main window. A running instance MUST ignore a second start with this argument. Without a tray it MUST exit, because nothing would show that it runs.

#### Scenario: First browser download while the application is closed
- **WHEN** the browser hands over a download and only the daemon runs
- **THEN** the application appears in the tray and asks for that download, and the main window stays closed

#### Scenario: Application already runs
- **WHEN** a second process is started with `--background`
- **THEN** it ends and no window is opened, raised or focused
