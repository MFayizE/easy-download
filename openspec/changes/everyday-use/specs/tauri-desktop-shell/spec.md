## RENAMED Requirements

- FROM: `### Requirement: Tray Minimize Destroys the Window`
- TO: `### Requirement: Closing to the Tray Destroys the Window`

## MODIFIED Requirements

### Requirement: Closing to the Tray Destroys the Window
Closing to the tray SHALL persist UI state and then call `window.destroy()` so the WebView process is released, and restoring SHALL recreate the window via `WebviewWindowBuilder` with the saved geometry and a full resync. While the window is destroyed the combined desktop-plus-daemon RSS MUST stay below `40 MB`. Minimizing SHALL keep the window in the taskbar and MUST lower the rate of its updates.

#### Scenario: Tray-idle memory budget
- **WHEN** the window is destroyed, no downloads are active, and the process set has settled for `30 s` on Windows, macOS, and Linux
- **THEN** combined RSS of the shell, any WebView helper processes, and `downdeck-daemon` MUST be below `40 MB`, measured and recorded verbatim

#### Scenario: Restore recreates state, not a hidden window
- **WHEN** the user restores from the tray after a destroy
- **THEN** a new window MUST be built at the saved geometry, the table MUST resync from the daemon, and no hidden WebView MUST have existed in between

#### Scenario: Minimize
- **WHEN** the user minimizes the main window
- **THEN** the window MUST stay in the taskbar, and restoring it MUST resync the list

#### Scenario: First closed window
- **WHEN** the user closes the main window to the tray for the first time
- **THEN** one OS notification MUST say that Downdeck goes on and where its icon is, and later closes MUST NOT repeat it

## ADDED Requirements

### Requirement: Notifications Outside of the Main Window
The shell SHALL send an OS notification when a download completes, fails or needs a new link while Silent Mode is on or the main window does not have the focus. A failure MUST name the short reason. At most one notification per `2 s` MUST appear, and no window MUST be raised.

#### Scenario: Window behind another program
- **WHEN** a download completes while another program has the focus
- **THEN** an OS notification MUST name the file, and that program MUST keep the focus

#### Scenario: Window in use
- **WHEN** a download completes while the main window has the focus and Silent Mode is off
- **THEN** the message MUST appear in the window, and no OS notification MUST be sent
