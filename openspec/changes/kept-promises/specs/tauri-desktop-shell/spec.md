## ADDED Requirements

### Requirement: Outdated Daemon Is Replaced
The desktop application SHALL replace a running daemon of its own data folder when the version of the daemon is lower than its own, or when the program file of the daemon was replaced since its start. It MUST use the graceful shutdown, MUST wait while a running download would lose its progress, and MUST leave a daemon with a higher version alone.

#### Scenario: Update while a download runs
- **WHEN** the application of a new version starts, and the daemon of the old one still runs with a download that can go on
- **THEN** the daemon is replaced, and the download goes on where it was

#### Scenario: Download that cannot go on
- **WHEN** a running download would have to begin again
- **THEN** the daemon is replaced after it has ended

### Requirement: Installer Replaces Files in Use
The Windows installer SHALL stop the daemon of the installation before it copies files, and SHALL replace program files that are still in use without an error. The uninstaller SHALL leave no program file behind.

#### Scenario: Update over a running version
- **WHEN** the installer runs while the daemon and the browser connector of the old version run
- **THEN** all program files are the new ones, and the installer reports success
