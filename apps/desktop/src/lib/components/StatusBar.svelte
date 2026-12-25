<script lang="ts">
  import { untrack } from "svelte";
  import { formatBytes, formatSpeed } from "../format";
  import PowerActionSelect from "./PowerActionSelect.svelte";
  import SpeedSparkline from "./SpeedSparkline.svelte";
  import type { DiskSpaceView, SessionPowerAction, StatsView } from "../types";

  let {
    stats,
    portable,
    powerAction,
    onPowerAction,
    onSetSpeedLimit,
    diskSpace = null,
  }: {
    stats: StatsView;
    portable: boolean;
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
    onSetSpeedLimit?: (maxBps: number | null) => void;
    diskSpace?: DiskSpaceView | null;
  } = $props();

  const LIMIT_REASONS: Partial<Record<string, string>> = {
    manual: "set by you",
    schedule: "schedule",
    rtt_bufferbloat: "busy connection",
  };

  const SPEED_PRESETS: readonly { label: string; bps: number | null }[] = [
    { label: "Unlimited", bps: null },
    { label: "Turtle / Gaming (512 KB/s)", bps: 512_000 },
    { label: "1 MB/s", bps: 1_000_000 },
    { label: "5 MB/s", bps: 5_000_000 },
    { label: "10 MB/s", bps: 10_000_000 },
    { label: "25 MB/s", bps: 25_000_000 },
  ];

  const limitReason = $derived(LIMIT_REASONS[stats.throttleReason ?? ""]);
  let speedHistory = $state<number[]>([]);
  let limitMenuOpen = $state(false);

  $effect(() => {
    const bps = stats.globalBps;
    untrack(() => {
      speedHistory = [...speedHistory.slice(-29), bps];
    });
  });

  function pickLimit(bps: number | null) {
    limitMenuOpen = false;
    onSetSpeedLimit?.(bps);
  }
</script>

<svelte:window
  onclick={() => (limitMenuOpen = false)}
  onkeydown={(e) => {
    if (e.key === "Escape") limitMenuOpen = false;
  }}
/>

<footer class="status-bar">
  <div class="speed-wrap">
    <button
      type="button"
      class="speed-group"
      aria-haspopup="menu"
      aria-expanded={limitMenuOpen}
      title="Total speed — click to set quick speed limit"
      onclick={(e) => {
        e.stopPropagation();
        if (onSetSpeedLimit) limitMenuOpen = !limitMenuOpen;
      }}
    >
      <SpeedSparkline samples={speedHistory} width={72} height={16} />
      <span class="num">↓ {formatSpeed(stats.globalBps)}</span>
    </button>
    {#if limitMenuOpen}
      <div class="speed-menu" role="menu" aria-label="Quick speed limit" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={() => {}}>
        <div class="menu-head">Speed limit</div>
        {#each SPEED_PRESETS as p (p.label)}
          {@const active = (p.bps === null && stats.effectiveMaxBps == null) || stats.effectiveMaxBps === p.bps}
          <button
            type="button"
            class="menu-opt"
            class:active
            role="menuitemradio"
            aria-checked={active}
            onclick={() => pickLimit(p.bps)}
          >
            <span>{p.label}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>
  {#if limitReason && stats.effectiveMaxBps != null}
    <span class="badge warn" title="Active speed limit">
      Limit {formatSpeed(stats.effectiveMaxBps)} ({limitReason})
    </span>
  {/if}
  <span><span class="num">{stats.active}</span> active</span>
  <span><span class="num">{stats.queued}</span> queued</span>
  {#if diskSpace && diskSpace.availableBytes > 0}
    <span
      class:badge={diskSpace.lowSpace}
      class:warn={diskSpace.lowSpace}
      title={diskSpace.lowSpace
        ? `Low disk space on download drive (${diskSpace.fsKind})`
        : `Free space on download drive (${diskSpace.fsKind})`}
    >
      <span class="num">{formatBytes(diskSpace.availableBytes)}</span> free
    </span>
  {/if}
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
    position: relative;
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
  }
  .speed-wrap {
    position: relative;
    display: inline-flex;
    align-items: center;
  }
  .speed-group {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    height: 22px;
    padding: 0 6px;
    margin-left: -6px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: inherit;
    cursor: pointer;
  }
  .speed-group:hover {
    background: var(--bg-hover);
  }
  .speed-group > .num {
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .speed-menu {
    position: absolute;
    left: 0;
    bottom: calc(100% + 6px);
    z-index: 40;
    min-width: 204px;
    padding: 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .menu-head {
    padding: 4px 8px;
    font-size: 10.5px;
    font-weight: var(--fw-bold);
    letter-spacing: 0.05em;
    text-transform: uppercase;
    color: var(--text-muted);
  }
  .menu-opt {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6px 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    text-align: left;
    cursor: pointer;
  }
  .menu-opt:hover {
    background: var(--bg-hover);
  }
  .menu-opt.active {
    background: var(--bg-selected);
    color: var(--accent);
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
