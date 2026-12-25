<script lang="ts">
  import { untrack } from "svelte";
  import { formatSpeed } from "../format";
  import PowerActionSelect from "./PowerActionSelect.svelte";
  import SpeedSparkline from "./SpeedSparkline.svelte";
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
  let speedHistory = $state<number[]>([]);

  $effect(() => {
    const bps = stats.globalBps;
    untrack(() => {
      speedHistory = [...speedHistory.slice(-29), bps];
    });
  });
</script>

<footer class="status-bar">
  <span class="speed-group" title="Total speed">
    <SpeedSparkline samples={speedHistory} width={72} height={16} />
    <span class="num">↓ {formatSpeed(stats.globalBps)}</span>
  </span>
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
    <PowerActionSelect value={powerAction} onChange={onPowerAction} />
  </label>
</footer>

<style>
  .status-bar {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    height: var(--status-h);
    padding: 0 var(--sp-4);
    border-top: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    white-space: nowrap;
    overflow: hidden;
  }
  .speed-group {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .speed-group > .num {
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .badge {
    padding: 1px 7px;
  }
  .after {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-left: auto;
  }
  .after :global(select) {
    height: 22px;
    padding: 0 6px;
    border: var(--hairline) solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .after :global(select:hover) {
    background: var(--bg-hover);
  }
  .after :global(select:focus-visible) {
    outline-offset: -2px;
  }
</style>
