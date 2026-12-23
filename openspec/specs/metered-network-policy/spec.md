# metered-network-policy Specification

## Purpose

Defines optional automatic pausing on metered connections such as mobile hotspots, and automatic resuming afterwards.

## Requirements

### Requirement: Off by Default With One Suggestion
Automatic pausing MUST be off until the user turns it on. The first time a metered connection is detected while a download runs, the desktop app SHALL offer the setting once and MUST NOT repeat the offer after it is dismissed.

#### Scenario: Default behaviour
- **WHEN** the computer joins a metered network and the setting was never changed
- **THEN** downloads continue and the offer is shown at most once

#### Scenario: Offer dismissed
- **WHEN** the user dismisses the offer and later joins another metered network, including after a restart
- **THEN** no offer is shown

### Requirement: Platform Detection
Detection SHALL use the operating system's own connection cost information: Network List Manager on Windows, NetworkManager on Linux, and the Network framework on macOS. An unknown, unavailable or failing source MUST be treated as not metered. Detection MUST NOT send network traffic.

#### Scenario: Metered states recognised
- **WHEN** the system reports a fixed, variable, roaming or over-limit connection on Windows, `yes` or `guess-yes` on Linux, or an expensive or constrained path on macOS
- **THEN** the connection is treated as metered

#### Scenario: Server without NetworkManager
- **WHEN** the daemon runs in a container or on a server without NetworkManager and the setting is on
- **THEN** downloads continue and the status is shown as unknown

#### Scenario: Detection error
- **WHEN** the system call fails, times out after `2 s` or returns an undefined value
- **THEN** the daemon does not crash or pause, and records one diagnostic message

### Requirement: Reversible Automatic Pause
When the setting is on, the daemon SHALL pause running and queued downloads within `35 s` of a connection becoming metered, and SHALL resume them within `35 s` of leaving it. It MUST resume only downloads that it paused for this reason. The reason MUST survive a daemon restart.

#### Scenario: Pause and resume
- **WHEN** a hotspot is joined and later left
- **THEN** active downloads pause and then resume from their saved position

#### Scenario: Manual pause wins
- **WHEN** a user manually pauses a download before or during the metered period
- **THEN** the download stays paused after the metered connection ends

#### Scenario: Manual resume wins
- **WHEN** a user resumes an automatically paused download while still on the metered connection
- **THEN** it runs and is not paused again until the connection has changed

#### Scenario: Restart while metered
- **WHEN** the daemon restarts between the automatic pause and the return to an unmetered connection
- **THEN** the downloads still resume automatically

#### Scenario: Kill switch unaffected
- **WHEN** the VPN kill switch has paused a download and the connection becomes unmetered
- **THEN** the download stays paused

### Requirement: Daemon-Only Detection Code
Detection code and its dependencies MUST be present only in the daemon. They MUST NOT appear in `downdeck`, the native messaging host or the plugin host. They MUST add no crate on Linux or Windows.

#### Scenario: Boundary check
- **WHEN** CI inspects the dependency trees on all six targets
- **THEN** `zbus` and `block2` are absent from `downdeck`, `downdeck-native-host` and `downdeck-plugin-host`, and the Linux and Windows daemon trees gain no crate from this feature
