## ADDED Requirements

### Requirement: Managed FFmpeg Installation
On Windows the Sidecar Manager SHALL offer one named LGPL build of `FFmpeg`, identified by its SHA-256 in the source code. It MUST refuse any other archive, MUST extract only the expected files, and MUST pin the SHA-256 of each of them. On other systems it SHALL name the way with the package manager and MUST NOT download anything.

#### Scenario: Another file at the same address
- **WHEN** the archive does not have the expected SHA-256
- **THEN** the installation is refused and no file remains

#### Scenario: Library beside the program changed
- **WHEN** one of the libraries in the folder of the program was changed, added or removed after the installation
- **THEN** the program is not started

### Requirement: Question About Helper Programs
The Windows installer and the first start SHALL offer the helper programs with a tick for each purpose, and MUST name for each program its publisher, licence, size and purpose. In the installer no tick MUST be set in advance, and on the start screen nothing MUST be downloaded before the user presses the button that names the size. The installers MUST NOT contain a helper program.

#### Scenario: Tick in the installer
- **WHEN** the user ticks "Save videos from sites such as YouTube" and Downdeck starts for the first time
- **THEN** it downloads and checks `yt-dlp` and Deno, shows the progress, and does not ask again

#### Scenario: No tick
- **WHEN** the user leaves both empty
- **THEN** nothing is downloaded, and the helpers can still be added from the bar at the bottom and in the settings

#### Scenario: Installed without pages
- **WHEN** Downdeck was installed silently, from the MSI, or on macOS or Linux
- **THEN** the start screen asks the same question

### Requirement: New Files From a Complete Download
For a complete video or sound file the application SHALL offer to save the sound as MP3, to make an MP4 that every player knows, and to save a part between two times. The new file MUST go beside the old one and MUST NOT replace any file. The user SHALL see the progress and be able to stop it.

#### Scenario: Name is taken
- **WHEN** `talk.mp3` exists and the user makes an MP3 from `talk.mkv`
- **THEN** the new file is `talk (1).mp3`

#### Scenario: Stopped
- **WHEN** the user stops the work
- **THEN** no part of the new file remains, and the download is unchanged

#### Scenario: FFmpeg is missing
- **WHEN** `FFmpeg` is not set up
- **THEN** the dialog offers to add it, instead of a failure
