# Spec Delta: Adaptive Segmentation & Smart Refresh

## Purpose
Provide a deterministic pure-Rust download state machine, EWMA throughput-delta and AIMD concurrency controller, `1 MiB`-aligned dynamic in-half splitting, tail-chunk hedging, range priority scheduling, and cryptographic 1-Click Smart Refresh protocol (`dm-core`).

## ADDED Requirements

### Requirement: Adaptive Throughput-Delta and AIMD Concurrency Control
The scheduler SHALL start at `1` stream (ramping to `2` when `Accept-Ranges: bytes` and `Content-Length >= 2 MiB`), scale by `+1` worker (up to `host_cap`, default `8`, max `16`) per `2.0 s` epoch only when EWMA throughput rises `>= 10%` with zero errors and `RTT_ewma <= 1.5 * RTT_base`, and halve concurrency on `429`/`503`/`403` with `Retry-After` clamped `[1 s, 300 s]`.

#### Scenario: Per-connection throttled server scales up to saturate capacity
- **WHEN** a local mock server caps each TCP connection at `2 MB/s` with `Accept-Ranges: bytes` on a `32 MiB` file
- **THEN** the adaptive controller SHALL scale worker concurrency upward across `2.0 s` epochs until aggregate throughput saturates without exceeding `host_cap`

#### Scenario: HTTP 429 storm triggers AIMD backoff and host policy learning
- **WHEN** a server returns `429 Too Many Requests` with `Retry-After: 2` during a 6-worker download
- **THEN** the controller MUST immediately halve target concurrency to `3`, pause new requests for `2 s`, and persist the lowered `host_cap` in `host_policies`

#### Scenario: Non-range or unknown-length server falls back to single sequential stream
- **WHEN** a server omits `Accept-Ranges: bytes` or `Content-Length`
- **THEN** the scheduler MUST execute with `1` sequential worker without splitting

### Requirement: Block-Aligned Dynamic In-Half Splitting and Tail-Chunk Hedging
When a worker completes its range and `active_workers < N`, the scheduler SHALL split the largest remaining active segment `[cursor, end)` (when `end - cursor >= 2 MiB`) at a `1 MiB`-aligned midpoint and assign `[mid, end)` to the idle worker. When only one remaining segment (`<= 4 MiB`) stalls at `< 20%` of download EWMA for `>= 3.0 s`, the scheduler SHALL spawn at most `1` hedged worker on a fresh connection and discard duplicate bytes below `committed_cursor`.

#### Scenario: Dynamic in-half split preserves non-overlapping partition invariant
- **WHEN** arbitrary sequences of worker completions, splits, pauses, and tail hedges execute under `proptest`
- **THEN** all segments MUST form an exact non-overlapping partition of `[0, total_len)` and final assembled bytes MUST match source bytes bit-for-bit

### Requirement: Range Priority Classes for Sequential and Media Preview Modes
The scheduler SHALL support `NormalSegmented`, `Sequential`, and `HeadTailPreview` priority modes. In `HeadTailPreview`, Priority-0 ranges covering the first `min(align_up(2% * len, 1 MiB), 16 MiB)` and last `min(align_up(2% * len, 1 MiB), 16 MiB)` MUST complete before filling the middle range, emitting `MediaPreviewReady`.

#### Scenario: HeadTailPreview prioritizes container header and trailing moov atom zones
- **WHEN** a `100 MiB` range-capable file is scheduled with `HeadTailPreview`
- **THEN** the first `2 MiB` and last `2 MiB` ranges MUST be assigned and flushed before middle segments `[2 MiB, 98 MiB)` are prioritized

### Requirement: Cryptographic 1-Click Expired Signed-URL Smart Refresh
When a resumable download receives `401`, `403`, or `410` mid-download, the engine SHALL flush completed blocks, pause into `AwaitingRefresh`, and emit `SmartRefreshRequired`. Upon receiving `new_url`, the engine MUST verify `new_content_length == saved_content_length` and validate identity via strong `ETag` match OR Block-0 (`<= 1 MiB`) BLAKE3 comparison against disk (restarting cleanly from byte `0` if `< 64 KiB` of Block 0 was ever durably written) before resuming.

#### Scenario: Refreshed signed URL serving same file resumes without data loss
- **WHEN** a paused `AwaitingRefresh` download receives a fresh signed URL with a different CDN `ETag` but identical `Content-Length` and matching Block-0 BLAKE3 digest
- **THEN** the engine SHALL swap to the new URL and resume from exact verified byte offsets

#### Scenario: Refreshed URL pointing to a different file is rejected
- **WHEN** a refreshed URL has mismatched `Content-Length` or mismatched Block-0 BLAKE3 digest
- **THEN** the engine MUST reject the refresh with `409 REFRESH_IDENTITY_MISMATCH` and leave `.edpart` untouched

### Requirement: Resume Remote-Identity Validation and Clean Restart Recovery
On resuming a paused download, the engine SHALL validate `ETag`, `Last-Modified`, and `Content-Length` (and require `206 Partial Content` on ranged resumes). If the remote resource changed, the engine MUST transition to `Failed(RemoteFileChanged)` without corrupting `.edpart`, and SHALL restart cleanly from byte `0` when resumed with `restart_from_zero: true` (`ezdl resume --restart`).

#### Scenario: Remote ETag or Content-Length change halts resume safely and supports clean restart
- **WHEN** a paused download resumes against a server whose `ETag` or `Content-Length` changed (or that replies `200 OK` instead of `206`)
- **THEN** the engine MUST transition to `Failed(RemoteFileChanged)` without overwriting `.edpart`, and calling `POST /v1/downloads/{id}/resume` with `restart_from_zero: true` (`ezdl resume --restart`) SHALL truncate and restart cleanly from byte `0`
