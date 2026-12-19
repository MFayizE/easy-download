use dm_protocol::v1::{PriorityMode, SegmentState};

/// Canonical alignment & BLAKE3 subtree block size (`1 MiB` = `2^10` BLAKE3 chunks).
pub const BLOCK_SIZE: u64 = 1_048_576;

/// Minimum file size required to activate multi-connection parallel splitting (`2 MiB`).
pub const MIN_PARALLEL_FILE_BYTES: u64 = 2 * BLOCK_SIZE;

/// Telemetry tick cadence (`500 ms`).
pub const TELEMETRY_TICK_MS: u64 = 500;

/// Adaptive concurrency control epoch duration (`2.0 s`).
pub const PROBE_EPOCH_MS: u64 = 2_000;

/// Cooldown after regression step-down (`4.0 s`).
pub const REGRESSION_COOLDOWN_MS: u64 = 4_000;

/// Default maximum connections per host.
pub const DEFAULT_HOST_CAP: u8 = 8;

/// Hard workspace ceiling on connections per download.
pub const HARD_MAX_CONNS: u8 = 16;

/// Clamped bounds for `Retry-After` headers (`[1 s, 300 s]`).
pub const RETRY_AFTER_MIN_MS: u64 = 1_000;
pub const RETRY_AFTER_MAX_MS: u64 = 300_000;

/// Exponential backoff ceiling (`60 s`).
pub const MAX_EXP_BACKOFF_MS: u64 = 60_000;

/// Tail-chunk hedging thresholds.
pub const HEDGE_MAX_REM_BYTES: u64 = 4 * BLOCK_SIZE;
pub const HEDGE_STALL_MS: u64 = 3_000;
pub const HEDGE_SPEED_RATIO: f64 = 0.20;

/// Priority-0 Head & Tail zone cap for `HeadTailPreview` (`16 MiB` each).
pub const HEAD_TAIL_MAX_ZONE_BYTES: u64 = 16 * BLOCK_SIZE;

const EWMA_SPEED_ALPHA: f64 = 0.30;
const EWMA_RTT_ALPHA: f64 = 0.25;
const SCALE_UP_GAIN_RATIO: f64 = 1.10;
const RTT_BLOAT_RATIO: f64 = 1.50;
const REGRESSION_RATIO: f64 = 0.85;

/// Side-effect actions emitted by the pure [`AdaptiveController`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchedulerAction {
    /// Persist a newly learned lower safe concurrency cap in `host_policies`.
    UpdateHostPolicy { learned_max_conns: u8 },
    /// Pause issuing new range requests until `resume_at_ms`.
    BackoffUntil { resume_at_ms: u64 },
}

/// Pure, simulated-clock-driven EWMA throughput-delta + AIMD concurrency controller.
#[derive(Debug, Clone)]
pub struct AdaptiveController {
    target_conns: u8,
    host_cap: u8,
    accept_ranges: bool,
    total_bytes: Option<u64>,
    ewma_bps: f64,
    prev_epoch_bps: f64,
    peak_bps_at_prev_n: f64,
    ewma_rtt_ms: f64,
    baseline_rtt_ms: f64,
    last_epoch_ms: u64,
    cooldown_until_ms: u64,
    backoff_until_ms: u64,
    errors_in_epoch: u32,
    consecutive_regressions: u8,
    backoff_attempts: u32,
    probe_initialized: bool,
    scaled_up_last_epoch: bool,
}

impl AdaptiveController {
    /// Initializes controller after initial probe completes (`N = 1`, immediately
    /// ramping to `2` when `accept_ranges && total_bytes >= 2 MiB`).
    pub fn new(
        accept_ranges: bool,
        total_bytes: Option<u64>,
        host_cap: u8,
        initial_rtt_ms: u64,
        now_ms: u64,
    ) -> Self {
        let clamped_cap = host_cap.clamp(1, HARD_MAX_CONNS);
        let parallel_eligible =
            accept_ranges && total_bytes.is_some_and(|sz| sz >= MIN_PARALLEL_FILE_BYTES);
        let initial_target = if parallel_eligible {
            2u8.min(clamped_cap)
        } else {
            1
        };

        #[allow(clippy::cast_precision_loss)]
        let base_rtt = (initial_rtt_ms.max(1)) as f64;

        Self {
            target_conns: initial_target,
            host_cap: clamped_cap,
            accept_ranges,
            total_bytes,
            ewma_bps: 0.0,
            prev_epoch_bps: 0.0,
            peak_bps_at_prev_n: 0.0,
            ewma_rtt_ms: base_rtt,
            baseline_rtt_ms: base_rtt,
            last_epoch_ms: now_ms,
            cooldown_until_ms: now_ms,
            backoff_until_ms: now_ms,
            errors_in_epoch: 0,
            consecutive_regressions: 0,
            backoff_attempts: 0,
            probe_initialized: false,
            scaled_up_last_epoch: false,
        }
    }

    pub const fn target_conns(&self) -> u8 {
        self.target_conns
    }

    pub const fn host_cap(&self) -> u8 {
        self.host_cap
    }

    pub const fn ewma_bps(&self) -> f64 {
        self.ewma_bps
    }

    pub const fn is_backed_off(&self, now_ms: u64) -> bool {
        now_ms < self.backoff_until_ms
    }

    /// Feeds a `500 ms` telemetry sample (observed aggregate throughput + optional RTT).
    pub fn record_telemetry(&mut self, sample_bps: f64, sample_rtt_ms: Option<u64>) {
        if self.ewma_bps <= 0.0 {
            self.ewma_bps = sample_bps.max(0.0);
        } else {
            self.ewma_bps =
                EWMA_SPEED_ALPHA * sample_bps.max(0.0) + (1.0 - EWMA_SPEED_ALPHA) * self.ewma_bps;
        }

        if let Some(rtt) = sample_rtt_ms {
            #[allow(clippy::cast_precision_loss)]
            let rtt_f = (rtt.max(1)) as f64;
            if rtt_f < self.baseline_rtt_ms {
                self.baseline_rtt_ms = rtt_f;
            }
            self.ewma_rtt_ms = EWMA_RTT_ALPHA * rtt_f + (1.0 - EWMA_RTT_ALPHA) * self.ewma_rtt_ms;
        }
    }

    /// Applies AIMD multiplicative backoff (`N = max(1, N / 2)`) upon `429`, `503`,
    /// or mid-download rate-limit `403`, honoring `Retry-After` clamped `[1 s, 300 s]`.
    pub fn on_rate_limit(
        &mut self,
        retry_after_secs: Option<u64>,
        now_ms: u64,
    ) -> Vec<SchedulerAction> {
        self.errors_in_epoch = self.errors_in_epoch.saturating_add(1);
        self.consecutive_regressions = 0;
        self.scaled_up_last_epoch = false;

        let new_target = (self.target_conns / 2).max(1);
        self.target_conns = new_target;
        self.host_cap = self.host_cap.min(new_target);

        let delay_ms = if let Some(secs) = retry_after_secs {
            secs.saturating_mul(1_000)
                .clamp(RETRY_AFTER_MIN_MS, RETRY_AFTER_MAX_MS)
        } else {
            let shift = self.backoff_attempts.min(6);
            (1_000u64 << shift).min(MAX_EXP_BACKOFF_MS)
        };
        self.backoff_attempts = self.backoff_attempts.saturating_add(1);
        self.backoff_until_ms = now_ms.saturating_add(delay_ms);
        self.cooldown_until_ms = self.backoff_until_ms.saturating_add(REGRESSION_COOLDOWN_MS);
        self.last_epoch_ms = now_ms;

        vec![
            SchedulerAction::UpdateHostPolicy {
                learned_max_conns: self.host_cap,
            },
            SchedulerAction::BackoffUntil {
                resume_at_ms: self.backoff_until_ms,
            },
        ]
    }

    /// Evaluates the `2.0 s` control epoch and adjusts `target_conns` when warranted.
    pub fn evaluate_epoch(&mut self, now_ms: u64, max_splittable_rem_bytes: u64) -> u8 {
        if now_ms < self.last_epoch_ms.saturating_add(PROBE_EPOCH_MS) {
            return self.target_conns;
        }
        self.last_epoch_ms = now_ms;

        let parallel_eligible = self.accept_ranges
            && self
                .total_bytes
                .is_some_and(|sz| sz >= MIN_PARALLEL_FILE_BYTES);
        if !parallel_eligible {
            self.target_conns = 1;
            self.errors_in_epoch = 0;
            return 1;
        }

        if now_ms < self.backoff_until_ms {
            self.errors_in_epoch = 0;
            return self.target_conns;
        }

        if !self.probe_initialized {
            self.probe_initialized = true;
            self.prev_epoch_bps = self.ewma_bps;
            self.peak_bps_at_prev_n = self.ewma_bps;
            self.errors_in_epoch = 0;

            // After recording initial baseline epoch at N=2, probe N+1 if clean.
            if self.target_conns < self.host_cap
                && max_splittable_rem_bytes >= MIN_PARALLEL_FILE_BYTES
                && self.ewma_rtt_ms <= RTT_BLOAT_RATIO * self.baseline_rtt_ms
                && now_ms >= self.cooldown_until_ms
            {
                self.target_conns += 1;
                self.scaled_up_last_epoch = true;
            }
            return self.target_conns;
        }

        let errors = self.errors_in_epoch;
        self.errors_in_epoch = 0;
        self.backoff_attempts = 0;

        // Check for throughput regression (`< 85%` of peak for 2 consecutive epochs).
        if self.peak_bps_at_prev_n > 0.0
            && self.ewma_bps < REGRESSION_RATIO * self.peak_bps_at_prev_n
        {
            self.consecutive_regressions = self.consecutive_regressions.saturating_add(1);
            if self.consecutive_regressions >= 2 {
                self.target_conns = self.target_conns.saturating_sub(1).max(1);
                self.cooldown_until_ms = now_ms.saturating_add(REGRESSION_COOLDOWN_MS);
                self.consecutive_regressions = 0;
                self.scaled_up_last_epoch = false;
                self.prev_epoch_bps = self.ewma_bps;
                self.peak_bps_at_prev_n = self.ewma_bps;
                return self.target_conns;
            }
            return self.target_conns;
        }

        self.consecutive_regressions = 0;

        let marginal_gain_ok =
            self.prev_epoch_bps > 0.0 && self.ewma_bps >= SCALE_UP_GAIN_RATIO * self.prev_epoch_bps;
        let rtt_ok = self.ewma_rtt_ms <= RTT_BLOAT_RATIO * self.baseline_rtt_ms;

        if now_ms >= self.cooldown_until_ms
            && errors == 0
            && rtt_ok
            && self.target_conns < self.host_cap
            && max_splittable_rem_bytes >= MIN_PARALLEL_FILE_BYTES
            && (!self.scaled_up_last_epoch || marginal_gain_ok)
        {
            self.peak_bps_at_prev_n = self.peak_bps_at_prev_n.max(self.ewma_bps);
            self.prev_epoch_bps = self.ewma_bps;
            self.target_conns += 1;
            self.scaled_up_last_epoch = true;
        } else {
            // Saturation hold: stop adding sockets when marginal gain < 10%.
            self.peak_bps_at_prev_n = self.peak_bps_at_prev_n.max(self.ewma_bps);
            self.prev_epoch_bps = self.ewma_bps;
            self.scaled_up_last_epoch = false;
        }

        self.target_conns
    }
}

/// Priority tier assigned to a byte range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RangePriority {
    /// Priority-0: Head and Tail container/header zones in `HeadTailPreview`.
    PreviewCritical = 0,
    /// Priority-1: Standard or sequential middle payload bytes.
    Standard = 1,
}

/// Single exclusive byte range lease `[start, end)` owned by at most one primary
/// worker (and optionally one speculative hedged sibling on slow tail stalls).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentLease {
    pub id: u32,
    pub start: u64,
    pub end: u64,
    pub cursor: u64,
    pub verified_cursor: u64,
    pub state: SegmentState,
    pub priority: RangePriority,
    pub hedged_active: bool,
    pub last_progress_ms: u64,
    pub stall_since_ms: Option<u64>,
    pub worker_ewma_bps: u64,
}

impl SegmentLease {
    pub const fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.cursor)
    }

    pub const fn is_done(&self) -> bool {
        matches!(self.state, SegmentState::Done)
    }
}

/// Result of submitting a received byte slice to [`SegmentPlan::accept_bytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcceptedWrite {
    pub write_offset: u64,
    pub trim_prefix: usize,
    pub accepted_len: usize,
    pub segment_completed: bool,
    pub cancel_sibling_hedge: bool,
    pub media_preview_ready: bool,
}

/// Request to spawn a single speculative hedged worker on a stalled final tail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HedgeRequest {
    pub segment_id: u32,
    pub start: u64,
    pub end: u64,
}

/// Pure, deterministic segment planner maintaining a strict non-overlapping
/// partition of `[0, total_bytes)` with `1 MiB`-aligned splitting, priority
/// classes, and tail-chunk hedging.
#[derive(Debug, Clone)]
pub struct SegmentPlan {
    total_bytes: u64,
    priority_mode: PriorityMode,
    segments: Vec<SegmentLease>,
    next_id: u32,
    preview_ready_emitted: bool,
}

impl SegmentPlan {
    /// Builds the initial partition for a file of known length `total_bytes`.
    pub fn new(total_bytes: u64, priority_mode: PriorityMode) -> Self {
        let mut plan = Self {
            total_bytes,
            priority_mode,
            segments: Vec::new(),
            next_id: 0,
            preview_ready_emitted: false,
        };

        if total_bytes == 0 {
            return plan;
        }

        match priority_mode {
            PriorityMode::NormalSegmented | PriorityMode::Sequential => {
                plan.push_segment(0, total_bytes, RangePriority::Standard);
            }
            PriorityMode::HeadTailPreview => {
                let raw_zone = total_bytes.div_ceil(50); // 2%
                let zone = align_up(raw_zone, BLOCK_SIZE).min(HEAD_TAIL_MAX_ZONE_BYTES);

                if zone.saturating_mul(2) >= total_bytes {
                    plan.push_segment(0, total_bytes, RangePriority::PreviewCritical);
                } else {
                    let tail_start = align_down(total_bytes - zone, BLOCK_SIZE);
                    if tail_start <= zone {
                        plan.push_segment(0, total_bytes, RangePriority::PreviewCritical);
                    } else {
                        plan.push_segment(0, zone, RangePriority::PreviewCritical);
                        plan.push_segment(zone, tail_start, RangePriority::Standard);
                        plan.push_segment(tail_start, total_bytes, RangePriority::PreviewCritical);
                    }
                }
            }
        }

        plan
    }

    /// Reconstructs a [`SegmentPlan`] from persisted SQLite checkpoints on resume,
    /// preserving `HeadTailPreview` priority classification where zones match.
    pub fn from_checkpoints(
        total_bytes: u64,
        priority_mode: PriorityMode,
        checkpoints: &[crate::traits::SegmentCheckpoint],
    ) -> Self {
        let mut max_id: u32 = 0;
        let mut segments = Vec::with_capacity(checkpoints.len());
        let zone = total_bytes
            .div_ceil(50)
            .div_ceil(BLOCK_SIZE)
            .saturating_mul(BLOCK_SIZE)
            .min(HEAD_TAIL_MAX_ZONE_BYTES);
        let tail_start = align_down(total_bytes.saturating_sub(zone), BLOCK_SIZE);

        for cp in checkpoints {
            max_id = max_id.max(cp.segment_id.saturating_add(1));
            let priority = if priority_mode == PriorityMode::HeadTailPreview
                && (cp.start_offset < zone || cp.end_offset > tail_start)
            {
                RangePriority::PreviewCritical
            } else {
                RangePriority::Standard
            };
            let is_done = cp.done || cp.verified_cursor >= cp.end_offset;
            segments.push(SegmentLease {
                id: cp.segment_id,
                start: cp.start_offset,
                end: cp.end_offset,
                cursor: cp.verified_cursor,
                verified_cursor: cp.verified_cursor,
                state: if is_done {
                    SegmentState::Done
                } else {
                    SegmentState::Pending
                },
                priority,
                hedged_active: false,
                last_progress_ms: 0,
                stall_since_ms: None,
                worker_ewma_bps: 0,
            });
        }

        Self {
            total_bytes,
            priority_mode,
            segments,
            next_id: max_id,
            preview_ready_emitted: false,
        }
    }

    /// Synchronizes an active segment's live in-flight cursor into the plan
    /// immediately before evaluating a dynamic split or tail hedge.
    pub fn sync_live_cursor(&mut self, segment_id: u32, live_cursor: u64) {
        if let Some(seg) = self.segments.iter_mut().find(|s| s.id == segment_id) {
            seg.cursor = seg.cursor.max(live_cursor).min(seg.end);
        }
    }

    /// Marks an active segment `Done` after its worker finishes cleanly.
    pub fn mark_segment_done(&mut self, segment_id: u32) -> bool {
        if let Some(seg) = self.segments.iter_mut().find(|s| s.id == segment_id) {
            seg.cursor = seg.end;
            seg.verified_cursor = seg.end;
            seg.state = SegmentState::Done;
            seg.hedged_active = false;
        }
        self.check_preview_ready()
    }

    /// Returns the `segment_id` of the best donor candidate for dynamic splitting
    /// so the caller can lock its live cursor before invoking [`Self::split_segment_at`].
    pub fn pick_split_donor(&self) -> Option<u32> {
        let preview_pending = self.priority_mode == PriorityMode::HeadTailPreview
            && self
                .segments
                .iter()
                .any(|s| s.priority == RangePriority::PreviewCritical && !s.is_done());

        match self.priority_mode {
            PriorityMode::Sequential => self
                .segments
                .iter()
                .filter(|s| {
                    s.state == SegmentState::Active && s.remaining() >= MIN_PARALLEL_FILE_BYTES
                })
                .min_by_key(|s| s.start)
                .map(|s| s.id),
            PriorityMode::NormalSegmented | PriorityMode::HeadTailPreview => self
                .segments
                .iter()
                .filter(|s| {
                    s.state == SegmentState::Active
                        && s.remaining() >= MIN_PARALLEL_FILE_BYTES
                        && (!preview_pending || s.priority == RangePriority::PreviewCritical)
                })
                .max_by_key(|s| s.remaining())
                .map(|s| s.id),
        }
    }

    /// Splits a specific active donor segment at a `1 MiB`-aligned midpoint above
    /// `live_cursor`, returning `(old_donor_new_end, new_child_lease)`.
    pub fn split_segment_with_live_cursor(
        &mut self,
        donor_id: u32,
        live_cursor: u64,
        now_ms: u64,
    ) -> Option<(u64, SegmentLease)> {
        let idx = self.segments.iter().position(|s| s.id == donor_id)?;
        let victim = &mut self.segments[idx];
        victim.cursor = victim.cursor.max(live_cursor).min(victim.end);
        let rem = victim.remaining();
        if victim.state != SegmentState::Active || rem < MIN_PARALLEL_FILE_BYTES {
            return None;
        }
        let raw_mid = victim.cursor.saturating_add(rem / 2);
        let mut mid = align_up(raw_mid, BLOCK_SIZE);
        if mid >= victim.end {
            mid = align_down(raw_mid, BLOCK_SIZE);
        }
        if mid <= victim.cursor || mid >= victim.end {
            return None;
        }
        let old_end = victim.end;
        let priority = victim.priority;
        victim.end = mid;

        let new_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let new_seg = SegmentLease {
            id: new_id,
            start: mid,
            end: old_end,
            cursor: mid,
            verified_cursor: mid,
            state: SegmentState::Active,
            priority,
            hedged_active: false,
            last_progress_ms: now_ms,
            stall_since_ms: None,
            worker_ewma_bps: 0,
        };
        self.segments.insert(idx + 1, new_seg.clone());
        Some((mid, new_seg))
    }

    /// Returns a snapshot of all segments formatted as [`crate::traits::SegmentCheckpoint`].
    pub fn to_checkpoints(&self) -> Vec<crate::traits::SegmentCheckpoint> {
        self.segments
            .iter()
            .map(|s| crate::traits::SegmentCheckpoint {
                segment_id: s.id,
                start_offset: s.start,
                end_offset: s.end,
                verified_cursor: s.verified_cursor,
                done: s.is_done(),
            })
            .collect()
    }

    /// Assigns the highest-priority `Pending` segment without splitting.
    pub fn assign_next_pending(&mut self, now_ms: u64) -> Option<SegmentLease> {
        let pending_idx = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state == SegmentState::Pending)
            .min_by_key(|(_, s)| (s.priority, s.start))
            .map(|(idx, _)| idx)?;
        let seg = &mut self.segments[pending_idx];
        seg.state = SegmentState::Active;
        seg.last_progress_ms = now_ms;
        Some(seg.clone())
    }

    /// Resets any `Active` segment back to `Pending` starting from `verified_cursor`
    /// while preserving `Done` segments (used during rate-limit retry rounds).
    pub fn reset_active_to_pending(&mut self) {
        self.pause_all();
    }

    /// Returns current controller-visible preview-ready flag without mutating.
    pub const fn preview_ready_emitted(&self) -> bool {
        self.preview_ready_emitted
    }

    /// Exposes `check_preview_ready` check for the daemon coordinator.
    pub fn has_pending_preview_zones(&self) -> bool {
        self.priority_mode == PriorityMode::HeadTailPreview
            && self
                .segments
                .iter()
                .any(|s| s.priority == RangePriority::PreviewCritical && !s.is_done())
    }

    fn push_segment(&mut self, start: u64, end: u64, priority: RangePriority) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.segments.push(SegmentLease {
            id,
            start,
            end,
            cursor: start,
            verified_cursor: start,
            state: SegmentState::Pending,
            priority,
            hedged_active: false,
            last_progress_ms: 0,
            stall_since_ms: None,
            worker_ewma_bps: 0,
        });
        id
    }

    pub const fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn segments(&self) -> &[SegmentLease] {
        &self.segments
    }

    pub fn active_count(&self) -> usize {
        self.segments
            .iter()
            .filter(|s| s.state == SegmentState::Active)
            .count()
    }

    pub fn is_complete(&self) -> bool {
        self.segments.iter().all(SegmentLease::is_done)
    }

    pub fn max_splittable_remaining(&self) -> u64 {
        self.segments
            .iter()
            .filter(|s| !s.is_done())
            .map(SegmentLease::remaining)
            .max()
            .unwrap_or(0)
    }

    /// Assigns the next `Pending` segment (honoring priority classes) OR performs
    /// a `1 MiB`-aligned dynamic in-half split when `active_count < target_conns`.
    pub fn assign_or_split(&mut self, target_conns: u8, now_ms: u64) -> Option<SegmentLease> {
        if self.active_count() >= usize::from(target_conns) {
            return None;
        }

        // 1. Prefer highest-priority pending segment (Head/Tail PreviewCritical before Standard).
        let pending_idx = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.state == SegmentState::Pending)
            .min_by_key(|(_, s)| (s.priority, s.start))
            .map(|(idx, _)| idx);

        if let Some(idx) = pending_idx {
            let seg = &mut self.segments[idx];
            seg.state = SegmentState::Active;
            seg.last_progress_ms = now_ms;
            return Some(seg.clone());
        }

        // 2. Otherwise dynamically split the best active segment at a `1 MiB` boundary.
        self.try_dynamic_split(now_ms)
    }

    /// Splits the largest splittable active segment (or earliest in `Sequential`
    /// mode) at a `1 MiB`-aligned midpoint when `remaining >= 2 MiB`.
    pub fn try_dynamic_split(&mut self, now_ms: u64) -> Option<SegmentLease> {
        // In HeadTailPreview, do not split Standard middle segments until all
        // Priority-0 PreviewCritical segments are complete.
        let preview_pending = self.priority_mode == PriorityMode::HeadTailPreview
            && self
                .segments
                .iter()
                .any(|s| s.priority == RangePriority::PreviewCritical && !s.is_done());

        let victim_idx = match self.priority_mode {
            PriorityMode::Sequential => self
                .segments
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.state == SegmentState::Active && s.remaining() >= MIN_PARALLEL_FILE_BYTES
                })
                .min_by_key(|(_, s)| s.start)
                .map(|(idx, _)| idx),
            PriorityMode::NormalSegmented | PriorityMode::HeadTailPreview => self
                .segments
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.state == SegmentState::Active
                        && s.remaining() >= MIN_PARALLEL_FILE_BYTES
                        && (!preview_pending || s.priority == RangePriority::PreviewCritical)
                })
                .max_by_key(|(_, s)| s.remaining())
                .map(|(idx, _)| idx),
        }?;

        let victim = &self.segments[victim_idx];
        let rem = victim.remaining();
        let raw_mid = victim.cursor.saturating_add(rem / 2);
        let mut mid = align_up(raw_mid, BLOCK_SIZE);
        if mid >= victim.end {
            mid = align_down(raw_mid, BLOCK_SIZE);
        }
        if mid <= victim.cursor || mid >= victim.end {
            return None;
        }

        let old_end = victim.end;
        let priority = victim.priority;
        self.segments[victim_idx].end = mid;

        let new_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let new_seg = SegmentLease {
            id: new_id,
            start: mid,
            end: old_end,
            cursor: mid,
            verified_cursor: mid,
            state: SegmentState::Active,
            priority,
            hedged_active: false,
            last_progress_ms: now_ms,
            stall_since_ms: None,
            worker_ewma_bps: 0,
        };
        self.segments.insert(victim_idx + 1, new_seg.clone());
        Some(new_seg)
    }

    /// Accepts a chunk arriving at `[offset, offset + len)` for `segment_id`,
    /// trimming any already-committed duplicate prefix (for tail hedging) and
    /// advancing `verified_cursor` ONLY at completed `1 MiB` block boundaries
    /// (plus final EOF partial block).
    pub fn accept_bytes(
        &mut self,
        segment_id: u32,
        offset: u64,
        len: usize,
        worker_bps: u64,
        now_ms: u64,
    ) -> Option<AcceptedWrite> {
        let seg = self.segments.iter_mut().find(|s| s.id == segment_id)?;
        if seg.is_done() || len == 0 {
            return Some(AcceptedWrite {
                write_offset: seg.cursor,
                trim_prefix: len,
                accepted_len: 0,
                segment_completed: seg.is_done(),
                cancel_sibling_hedge: false,
                media_preview_ready: false,
            });
        }

        let chunk_end = offset.saturating_add(len as u64);
        if chunk_end <= seg.cursor || offset >= seg.end {
            // Entire chunk is either already committed (losing hedged sibling)
            // or beyond a dynamically shrunk `seg.end`.
            return Some(AcceptedWrite {
                write_offset: seg.cursor,
                trim_prefix: len,
                accepted_len: 0,
                segment_completed: false,
                cancel_sibling_hedge: false,
                media_preview_ready: false,
            });
        }

        // Only advance contiguously from `seg.cursor`.
        if offset > seg.cursor {
            return None;
        }

        let trim_prefix = usize::try_from(seg.cursor - offset).unwrap_or(0);
        let effective_end = chunk_end.min(seg.end);
        let accepted_u64 = effective_end - seg.cursor;
        let accepted_len = usize::try_from(accepted_u64).unwrap_or(0);
        let write_offset = seg.cursor;

        seg.cursor = effective_end;
        seg.last_progress_ms = now_ms;
        seg.stall_since_ms = None;
        seg.worker_ewma_bps = worker_bps;

        // Enforce strict 1 MiB block-boundary `verified_cursor` invariant (plus final EOF).
        if seg.cursor == seg.end && seg.end == self.total_bytes {
            seg.verified_cursor = seg.end;
        } else {
            let aligned = align_down(seg.cursor, BLOCK_SIZE).max(seg.start);
            if aligned > seg.verified_cursor {
                seg.verified_cursor = aligned;
            }
        }

        let cancel_sibling_hedge = seg.hedged_active && accepted_len > 0;
        if cancel_sibling_hedge {
            seg.hedged_active = false;
        }

        let segment_completed = seg.cursor == seg.end;
        if segment_completed {
            seg.state = SegmentState::Done;
            // All non-EOF segment boundaries are 1 MiB aligned.
            if seg.end % BLOCK_SIZE == 0 || seg.end == self.total_bytes {
                seg.verified_cursor = seg.end;
            }
        }

        let media_preview_ready = self.check_preview_ready();

        Some(AcceptedWrite {
            write_offset,
            trim_prefix,
            accepted_len,
            segment_completed,
            cancel_sibling_hedge,
            media_preview_ready,
        })
    }

    /// Evaluates whether the sole remaining tail segment (`<= 4 MiB`) has
    /// stalled (`< 20%` of download EWMA or idle for `>= 3.0 s`) and should
    /// spawn at most 1 speculative hedged worker.
    pub fn check_tail_hedge(
        &mut self,
        download_ewma_bps: f64,
        now_ms: u64,
    ) -> Option<HedgeRequest> {
        let mut unfinished = self.segments.iter_mut().filter(|s| !s.is_done());
        let sole = unfinished.next()?;
        if unfinished.next().is_some() {
            return None;
        }

        if sole.state != SegmentState::Active
            || sole.hedged_active
            || sole.remaining() == 0
            || sole.remaining() > HEDGE_MAX_REM_BYTES
        {
            return None;
        }

        #[allow(clippy::cast_precision_loss)]
        let slow = download_ewma_bps > 0.0
            && (sole.worker_ewma_bps as f64) < HEDGE_SPEED_RATIO * download_ewma_bps;
        let idle = now_ms.saturating_sub(sole.last_progress_ms) >= HEDGE_STALL_MS;

        if slow {
            let since = *sole.stall_since_ms.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) >= HEDGE_STALL_MS {
                sole.hedged_active = true;
                return Some(HedgeRequest {
                    segment_id: sole.id,
                    start: sole.cursor,
                    end: sole.end,
                });
            }
        } else if idle {
            sole.hedged_active = true;
            return Some(HedgeRequest {
                segment_id: sole.id,
                start: sole.cursor,
                end: sole.end,
            });
        } else {
            sole.stall_since_ms = None;
        }

        None
    }

    /// Marks all active segments back to `Pending` starting from `verified_cursor`
    /// (used during pause or crash recovery).
    pub fn pause_all(&mut self) {
        for seg in &mut self.segments {
            if seg.state == SegmentState::Active {
                seg.cursor = seg.verified_cursor;
                seg.state = SegmentState::Pending;
                seg.hedged_active = false;
                seg.stall_since_ms = None;
            }
        }
    }

    fn check_preview_ready(&mut self) -> bool {
        if self.preview_ready_emitted || self.priority_mode != PriorityMode::HeadTailPreview {
            return false;
        }
        let all_critical_done = self
            .segments
            .iter()
            .filter(|s| s.priority == RangePriority::PreviewCritical)
            .all(SegmentLease::is_done);
        if all_critical_done {
            self.preview_ready_emitted = true;
            true
        } else {
            false
        }
    }

    /// Verifies all mathematical partition & alignment invariants (panics on violation).
    pub fn assert_invariants(&self) {
        if self.total_bytes == 0 {
            assert_eq!(self.segments.len(), 0);
            return;
        }
        let mut expected_start = 0u64;
        for seg in &self.segments {
            assert_eq!(
                seg.start, expected_start,
                "gap or overlap in segment partition"
            );
            assert!(seg.start < seg.end, "empty or inverted segment");
            assert!(seg.start <= seg.verified_cursor);
            assert!(seg.verified_cursor <= seg.cursor);
            assert!(seg.cursor <= seg.end);
            assert!(
                seg.verified_cursor % BLOCK_SIZE == 0 || seg.verified_cursor == self.total_bytes,
                "verified_cursor {} must be 1 MiB aligned or EOF {}",
                seg.verified_cursor,
                self.total_bytes
            );
            expected_start = seg.end;
        }
        assert_eq!(
            expected_start, self.total_bytes,
            "partition must cover [0, total_bytes)"
        );
    }
}

pub const fn align_up(value: u64, align: u64) -> u64 {
    if align == 0 {
        return value;
    }
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value.saturating_add(align - rem)
    }
}

pub const fn align_down(value: u64, align: u64) -> u64 {
    if align == 0 {
        return value;
    }
    value - (value % align)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn adaptive_controller_scales_up_holds_on_saturation_and_halves_on_429() {
        let mut ctrl = AdaptiveController::new(true, Some(100 * BLOCK_SIZE), 8, 20, 0);
        assert_eq!(ctrl.target_conns(), 2);

        // Epoch 1 baseline at 20 MB/s -> probes N=3
        ctrl.record_telemetry(20_000_000.0, Some(22));
        assert_eq!(ctrl.evaluate_epoch(2_000, 50 * BLOCK_SIZE), 3);

        // Epoch 2 gains +25% -> scales to N=4
        for _ in 0..8 {
            ctrl.record_telemetry(30_000_000.0, Some(23));
        }
        assert_eq!(ctrl.evaluate_epoch(4_000, 40 * BLOCK_SIZE), 4);

        // Epoch 3 gains < 10% (saturation) -> holds steady at N=4
        for _ in 0..8 {
            ctrl.record_telemetry(31_000_000.0, Some(23));
        }
        assert_eq!(ctrl.evaluate_epoch(6_000, 30 * BLOCK_SIZE), 4);

        // HTTP 429 with Retry-After: 5 -> halves N=2, updates host_cap=2, backs off 5s
        let actions = ctrl.on_rate_limit(Some(5), 7_000);
        assert_eq!(ctrl.target_conns(), 2);
        assert_eq!(ctrl.host_cap(), 2);
        assert!(ctrl.is_backed_off(11_999));
        assert!(!ctrl.is_backed_off(12_000));
        assert_eq!(
            actions,
            vec![
                SchedulerAction::UpdateHostPolicy {
                    learned_max_conns: 2
                },
                SchedulerAction::BackoffUntil {
                    resume_at_ms: 12_000
                },
            ]
        );
    }

    #[test]
    fn adaptive_controller_steps_down_on_two_regression_epochs_and_honors_non_range() {
        let non_range = AdaptiveController::new(false, Some(50 * BLOCK_SIZE), 8, 10, 0);
        assert_eq!(non_range.target_conns(), 1);

        let tiny = AdaptiveController::new(true, Some(BLOCK_SIZE), 8, 10, 0);
        assert_eq!(tiny.target_conns(), 1);

        let mut ctrl = AdaptiveController::new(true, Some(100 * BLOCK_SIZE), 8, 10, 0);
        ctrl.record_telemetry(100_000_000.0, Some(10));
        assert_eq!(ctrl.evaluate_epoch(2_000, 80 * BLOCK_SIZE), 3);

        // Drop sharply below 85% across 2 epochs
        for _ in 0..10 {
            ctrl.record_telemetry(50_000_000.0, Some(10));
        }
        assert_eq!(ctrl.evaluate_epoch(4_000, 70 * BLOCK_SIZE), 3);
        assert_eq!(ctrl.evaluate_epoch(6_000, 60 * BLOCK_SIZE), 2);
    }

    #[test]
    fn head_tail_preview_prioritizes_head_and_tail_before_middle() {
        let total = 100 * BLOCK_SIZE;
        let mut plan = SegmentPlan::new(total, PriorityMode::HeadTailPreview);
        plan.assert_invariants();
        assert_eq!(plan.segments().len(), 3);

        // First two assigned segments MUST be Head [0, 2 MiB) and Tail [98 MiB, 100 MiB).
        let s1 = plan.assign_or_split(4, 0).expect("head");
        let s2 = plan.assign_or_split(4, 0).expect("tail");
        assert_eq!((s1.start, s1.end), (0, 2 * BLOCK_SIZE));
        assert_eq!((s2.start, s2.end), (98 * BLOCK_SIZE, 100 * BLOCK_SIZE));

        let w1 = plan
            .accept_bytes(
                s1.id,
                0,
                usize::try_from(2 * BLOCK_SIZE).expect("usize"),
                10_000,
                100,
            )
            .expect("accept head");
        assert!(!w1.media_preview_ready);

        let w2 = plan
            .accept_bytes(
                s2.id,
                98 * BLOCK_SIZE,
                usize::try_from(2 * BLOCK_SIZE).expect("usize"),
                10_000,
                200,
            )
            .expect("accept tail");
        assert!(
            w2.media_preview_ready,
            "MediaPreviewReady must fire once head & tail complete"
        );
        plan.assert_invariants();
    }

    #[test]
    fn tail_hedging_triggers_on_stalled_final_chunk_and_discards_duplicates() {
        let total = 3 * BLOCK_SIZE;
        let mut plan = SegmentPlan::new(total, PriorityMode::NormalSegmented);
        let seg = plan.assign_or_split(4, 0).expect("assign");

        // Advance 1 MiB cleanly
        let _ = plan.accept_bytes(
            seg.id,
            0,
            usize::try_from(BLOCK_SIZE).expect("usize"),
            50_000_000,
            500,
        );
        // Stall at 1 MiB (remaining 2 MiB <= 4 MiB) for >= 3000 ms
        assert!(plan.check_tail_hedge(50_000_000.0, 2_000).is_none());
        let hedge = plan
            .check_tail_hedge(50_000_000.0, 3_600)
            .expect("tail hedge must trigger");
        assert_eq!(hedge.segment_id, seg.id);
        assert_eq!((hedge.start, hedge.end), (BLOCK_SIZE, total));

        // Second hedge check while active must return None (at most 1 hedged worker)
        assert!(plan.check_tail_hedge(50_000_000.0, 5_000).is_none());

        // Hedged worker delivers 1 MiB -> cancels sibling hedge
        let win = plan
            .accept_bytes(
                seg.id,
                BLOCK_SIZE,
                usize::try_from(BLOCK_SIZE).expect("usize"),
                40_000_000,
                3_800,
            )
            .expect("hedged win");
        assert!(win.cancel_sibling_hedge);
        assert_eq!(
            win.accepted_len,
            usize::try_from(BLOCK_SIZE).expect("usize")
        );

        // Stale duplicate from slow primary at offset BLOCK_SIZE is discarded
        let dup = plan
            .accept_bytes(seg.id, BLOCK_SIZE, 65_536, 1_000, 3_900)
            .expect("dup discarded");
        assert_eq!(dup.accepted_len, 0);
        plan.assert_invariants();
    }

    proptest! {
        #[test]
        fn random_splits_writes_and_pauses_preserve_partition_and_block_alignment(
            total_kib in 1u64..16_384,
            ops in prop::collection::vec((0u8..4, 1usize..524_288), 1..60),
        ) {
            let total_bytes = total_kib * 1024;
            let mut plan = SegmentPlan::new(total_bytes, PriorityMode::NormalSegmented);
            plan.assert_invariants();

            let mut now = 100u64;
            for (op, chunk_sz) in ops {
                now += 100;
                match op {
                    0 => {
                        let _ = plan.assign_or_split(8, now);
                    }
                    1 | 2 => {
                        let active_ids: Vec<(u32, u64, u64)> = plan
                            .segments()
                            .iter()
                            .filter(|s| s.state == SegmentState::Active)
                            .map(|s| (s.id, s.cursor, s.end))
                            .collect();
                        if let Some(&(id, cursor, end)) = active_ids.first() {
                            let len = usize::try_from((end - cursor).min(chunk_sz as u64)).unwrap_or(1);
                            let _ = plan.accept_bytes(id, cursor, len, 10_000_000, now);
                        }
                    }
                    _ => {
                        plan.pause_all();
                    }
                }
                plan.assert_invariants();
            }
        }
    }
}
