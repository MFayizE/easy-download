# routing-scheduling-and-throttling Specification

## Purpose

Specify the visual Smart Routing rule editor (CRUD over `/v1/rules` with daemon-side dry-run), daemon-enforced time-of-day bandwidth curves and queue scheduling, cross-platform RTT/bufferbloat adaptive throttling, and the Phase 1 `pause_all()` durability fix.

## Requirements

### Requirement: Visual Smart Routing Rule Editor
The UI SHALL provide an ordered, editable list of routing rules backed by `RoutingRuleSpec` over `/v1/rules`, with daemon-evaluated dry-run preview showing the winning rule and rendered destination. Validation MUST be performed by the daemon, and `target_dir` MUST be chosen through a Rust-side dialog and validated by the daemon.

#### Scenario: Dry-run shows the winning rule
- **WHEN** a sample URL and filename are entered
- **THEN** the editor MUST display the rule the daemon selected, the sanitized filename, and the final destination without enqueuing anything

#### Scenario: Invalid rule is rejected by the daemon
- **WHEN** a rule with an invalid regex, an unsafe `target_dir`, or `min_size_bytes > max_size_bytes` is saved
- **THEN** the daemon MUST reject it, the editor MUST show the error beside the field, and no rule MUST be persisted

#### Scenario: Reorder and edit persist
- **WHEN** rules are reordered and edited then saved, and the daemon restarts
- **THEN** the same order, priorities, and enabled flags MUST be returned by `GET /v1/rules`

### Requirement: Time-of-Day Speed Curves and Queue Scheduling
The daemon SHALL persist and enforce a weekly 7x24 speed curve (unlimited, a fixed limit, or queue paused) and queue start/stop windows in the local timezone, independent of the UI. The editor MUST allow painting by pointer and keyboard and MUST show the effective limit now.

#### Scenario: Curve is enforced with no UI running
- **WHEN** a limited hour begins while the window is destroyed and downloads are active
- **THEN** aggregate throughput MUST stay at or below the configured limit within `5 %` after a `5 s` settling time

#### Scenario: DST boundaries behave
- **WHEN** a schedule spans a daylight-saving transition
- **THEN** the daemon MUST apply the local wall-clock hour without skipping or doubling a window

#### Scenario: Invalid schedule is refused
- **WHEN** a schedule with overlapping or malformed windows is submitted
- **THEN** the daemon MUST reject it and keep the previous schedule

### Requirement: Cross-Platform RTT and Bufferbloat Adaptive Throttling
Adaptive throttling SHALL use measured RTT inflation against the baseline (`RTT_ewma` versus `RTT_base`) as its only automatic signal, lowering the global ceiling under sustained inflation and restoring it with hysteresis. It MUST NOT inspect other applications, windows, or processes and MUST work identically on Windows, macOS, and Linux including Wayland.

#### Scenario: Inflation reduces the ceiling, recovery restores it
- **WHEN** a simulated link raises RTT above `1.50x` baseline for several epochs and then returns to baseline
- **THEN** the effective limit MUST decrease during inflation and return to the configured ceiling after recovery without oscillating more than once per `T_epoch` window

#### Scenario: No window-spy dependency
- **WHEN** the dependency graph and requested OS permissions are inspected
- **THEN** no active-window, screen-capture, or accessibility-permission API MUST be used by throttling

#### Scenario: Throttle state is visible
- **WHEN** adaptive throttling is active
- **THEN** the UI MUST show baseline RTT, current RTT, inflation ratio, effective limit, and state from daemon data

### Requirement: pause_all Persists Paused State for Queued Downloads
`POST /v1/downloads/pause-all` SHALL transition every queued and running download to `Paused` in SQLite, emit `StateChanged` for each, and report a count covering both. After a daemon restart these downloads MUST remain `Paused`, and `resume-all` MUST re-admit them in original order.

#### Scenario: Queued items become durably paused
- **WHEN** 10 downloads are `Queued`, 2 are `Running`, and `pause-all` is called
- **THEN** all 12 MUST read `Paused` from `GET /v1/downloads`, 12 `StateChanged` events MUST be emitted, and the returned count MUST be `12`

#### Scenario: Restart does not resurrect paused items
- **WHEN** the daemon restarts after `pause-all`
- **THEN** none of the 12 downloads MUST start automatically and all MUST still be `Paused`

#### Scenario: Resume-all preserves order
- **WHEN** `resume-all` is called
- **THEN** the downloads MUST be re-admitted in their original queue order subject to the concurrency limit

### Requirement: Overflow Folder
The user MAY configure one overflow folder. When a new download of known size will not fit on its destination volume, the daemon SHALL use the overflow folder if the download fits there, and MUST tell the user. The choice MUST be made before data is written and MUST NOT change during a download. The folder MUST pass the same path checks as any other destination.

#### Scenario: Main volume too small
- **WHEN** a `20 GB` download is added, the main volume has `5 GB` free and the overflow volume has `100 GB` free
- **THEN** the file is saved in the overflow folder, and the change is shown in the list and events

#### Scenario: Neither volume fits
- **WHEN** neither volume has enough space
- **THEN** the download is refused with the sizes, and nothing is written

#### Scenario: Unknown size
- **WHEN** the server does not report a size
- **THEN** the normal destination is used

#### Scenario: Overflow folder unavailable
- **WHEN** the overflow drive is not connected
- **THEN** it is ignored, and the daemon does not create the folder at that path
