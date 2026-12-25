## MODIFIED Requirements

### Requirement: Daemon Adoption Without Implicit Spawning
The host SHALL resolve its mode with `dm_platform::resolve_app_dirs(None, current_exe)` so a host beside `.portable` is portable without arguments, adopt a running daemon via `GET /v1/health`, and MUST NOT spawn the daemon on `hello` or `status`. Only an explicit `start_daemon` request MAY spawn it. The extension sends one after a user gesture or while automatic capture is on. The host spawns it with the path from `downdeck-native-host.json`.

#### Scenario: Offline daemon is reported, not started
- **WHEN** `hello` arrives while no daemon runs
- **THEN** the response MUST report `daemon.state = "offline"` and no daemon process MUST be started

#### Scenario: Side-config trust boundary
- **WHEN** `downdeck-native-host.json` is group/world-writable, not owned by the current user (Unix), contains unknown fields, exceeds `4 KiB`, or names a file whose canonicalized name is not `downdeck-daemon[.exe]`
- **THEN** `start_daemon` MUST fail with `internal` and spawn nothing

## ADDED Requirements

### Requirement: Only the Reported File Is Taken Over
The host SHALL compare the size and type the daemon receives with `size_hint` and `mime_hint` of the intercept `enqueue`, and SHALL answer `confirm` with `matches`: `yes` for equal sizes, `no` for different sizes or a web page in place of a file, otherwise `unknown`. It MUST NOT commit a download with `no`.

#### Scenario: Same address, other file
- **WHEN** the browser reported 9,999 bytes and the daemon receives 10,000
- **THEN** `confirm` with `commit: true` answers `matches: "no"` and `committed: false`

#### Scenario: Login page in place of the file
- **WHEN** the browser reported `application/zip` without a size and the daemon receives `text/html`
- **THEN** `confirm` answers `matches: "no"`

### Requirement: Host Ends With Its Browser
The host process SHALL end when the browser closes the port, also while an event subscription is open.

#### Scenario: Port closes during a subscription
- **WHEN** the popup subscribed to events and the browser closes the port
- **THEN** no host process remains

### Requirement: Application Start on the First Download
At the first accepted `enqueue`, `enqueue_stream`, or `enqueue_media` of a session the host SHALL start `downdeck-desktop --background` from the folder of the daemon that `downdeck-native-host.json` names, under the same trust checks. It MUST do so at most once in a session, and a failure MUST NOT affect the download.

#### Scenario: User quits the application
- **WHEN** the user quits the application and the same session hands over another download
- **THEN** the application is not started again

#### Scenario: Only the daemon is installed
- **WHEN** no desktop application lies beside the daemon
- **THEN** nothing is started and the download continues

### Requirement: Connector Follows the Application
Browsers use a copy of the host in the data folder. At every start in standard mode the application SHALL replace this copy when it differs from its own host, also while a browser keeps the old one running. It MUST NOT write a registration, and MUST NOT touch a copy whose checked `downdeck-native-host.json` names the daemon of another installation.

#### Scenario: Application is updated while a browser runs
- **WHEN** the new version starts and the old host is in use
- **THEN** the old copy is moved aside, the new one takes its place, and the old one is removed at a later start

#### Scenario: No browser is connected
- **WHEN** `downdeck-native-host.json` is missing or fails its checks
- **THEN** no file is written

#### Scenario: Replacing fails
- **WHEN** the new copy cannot be put in place
- **THEN** the old copy is put back and browsers go on using it

### Requirement: Closed `inspect_media` and `enqueue_media` RPCs
`downdeck-native-host` v1 SHALL provide closed `inspect_media` and `enqueue_media` RPCs forwarding validated HTTP(S) page URLs (and, for `enqueue_media`, an optional `format_selector`, `filename`, and confined `dest_dir`) to `downdeck-daemon` `POST /v1/media/inspect` and `POST /v1/media/enqueue` with `allow_private_network = false`, enforcing the same rate limit and sanitizer rules as `enqueue_stream`.

#### Scenario: Unsafe scheme or option injection is rejected
- **WHEN** `inspect_media` or `enqueue_media` receives a non-HTTP(S) URL or a `format_selector` starting with `-`, exceeding 256 bytes, or containing control characters
- **THEN** the host MUST reject the request with `invalid_request` or `invalid_url` without calling the daemon

#### Scenario: `inspect_media` returns bounded quality options
- **WHEN** the daemon probes a video page via its verified `yt-dlp` sidecar
- **THEN** `inspect_media` returns bounded, control-char-stripped title, duration, DRM flag, and deduplicated quality options (including audio-only)
