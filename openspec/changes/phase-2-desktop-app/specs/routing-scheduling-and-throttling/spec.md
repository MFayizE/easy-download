# Spec Delta: Routing, Scheduling & Throttling

## Purpose
Specify the visual Smart Routing rule editor (CRUD over `/v1/rules` with daemon-side dry-run), daemon-enforced time-of-day bandwidth curves and queue scheduling, cross-platform RTT/bufferbloat adaptive throttling, and the Phase 1 `pause_all()` durability fix.

## ADDED Requirements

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
