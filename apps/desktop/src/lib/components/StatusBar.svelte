<script lang="ts">
  import { formatSpeed } from "../format";
  import type { SessionPowerAction, StatsView } from "../types";

  let {
    stats,
    portable,
    powerAction,
    onPowerAction,
  }: {
    stats: StatsView;
    portable: boolean;
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
  } = $props();

  const LIMIT_REASONS: Partial<Record<string, string>> = {
    manual: "set by you",
    schedule: "schedule",
    rtt_bufferbloat: "busy connection",
  };

  const limitReason = $derived(LIMIT_REASONS[stats.throttleReason ?? ""]);
</script>

<footer class="status-bar">
  <span class="num" title="Total speed">↓ {formatSpeed(stats.globalBps)}</span>
  {#if limitReason && stats.effectiveMaxBps != null}
    <span class="badge warn" title="Active speed limit">
      Limit {formatSpeed(stats.effectiveMaxBps)} ({limitReason})
    </span>
  {/if}
  <span><span class="num">{stats.active}</span> active</span>
  <span><span class="num">{stats.queued}</span> queued</span>
  <span role="status">
    {#if stats.meteredStatus === "metered"}
      <span class="badge warn" title="The current connection is metered">Metered</span>
    {/if}
  </span>
  {#if portable}<span class="badge">Portable</span>{/if}
  <label class="after">
    <span>When the queue is done:</span>
    <select
      aria-label="When the queue is done"
      value={powerAction}
      onchange={(e) => onPowerAction(e.currentTarget.value as SessionPowerAction)}
    >
      <option value="none">Do nothing</option>
      <option value="sleep">Sleep</option>
      <option value="shutdown">Shut down</option>
    </select>
  </label>
</footer>

<style>
  .status-bar {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    height: var(--status-h);
    padding: 0 var(--sp-3);
    border-top: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    white-space: nowrap;
    overflow: hidden;
  }
  .badge {
    padding: 0 6px;
  }
  .after {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    margin-left: auto;
  }
  .after select {
    height: 22px;
    border: 0;
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .after select:focus-visible {
    outline-offset: -2px;
  }
</style>
