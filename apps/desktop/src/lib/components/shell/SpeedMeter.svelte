<script lang="ts">
  import { formatSpeed } from "../../format";
  import type { StatsView } from "../../types";
  import Menu, { type MenuItem } from "../Menu.svelte";
  import SpeedSparkline from "./SpeedSparkline.svelte";

  /** The speed of all downloads, its last minute and its limit, on the deck of a window. */
  let {
    stats,
    active,
    disabled = false,
    onSetSpeedLimit,
    onOpenLimits,
  }: {
    stats: StatsView;
    /** Something loads. */
    active: boolean;
    disabled?: boolean;
    onSetSpeedLimit: (maxBps: number | null) => void;
    /** Without it, only the usual limits are offered. */
    onOpenLimits?: () => void;
  } = $props();

  const LIMITS_MB = [null, 0.5, 1, 5, 10, 25];
  const LIMIT_REASONS: Partial<Record<string, string>> = {
    schedule: "by schedule",
    rtt_bufferbloat: "busy connection",
  };
  /** One sample for each second, for a graph of the last minute. */
  const SAMPLES = 60;

  const limit = $derived(stats.effectiveMaxBps ?? null);
  const limitText = $derived.by(() => {
    if (limit === null) return "No speed limit";
    const reason = LIMIT_REASONS[stats.throttleReason ?? ""];
    return `Limit ${formatSpeed(limit)}${reason ? `, ${reason}` : ""}`;
  });

  let samples = $state.raw<number[]>([]);
  $effect(() => {
    if (!active) {
      samples = [];
      return;
    }
    const timer = setInterval(() => {
      samples = [...samples.slice(1 - SAMPLES), stats.globalBps];
    }, 1000);
    return () => clearInterval(timer);
  });

  let menuAt = $state<{ x: number; y: number } | null>(null);
  let menuWasOpen = false;

  function openMenu(e: MouseEvent & { currentTarget: HTMLElement }) {
    const { left, top } = e.currentTarget.getBoundingClientRect();
    menuAt = menuWasOpen ? null : { x: left, y: top - 6 };
    menuWasOpen = false;
  }

  const items = $derived.by((): MenuItem[] => {
    const limits: MenuItem[] = LIMITS_MB.map((mb) => {
      const bps = mb === null ? null : mb * 1_000_000;
      return {
        label: bps === null ? "No limit" : formatSpeed(bps),
        checked: limit === bps,
        run: () => onSetSpeedLimit(bps),
      };
    });
    return onOpenLimits
      ? [...limits, { label: "Another limit…", icon: "sliders", first: true, run: onOpenLimits }]
      : limits;
  });
</script>

<button
  type="button"
  class="meter"
  aria-haspopup="menu"
  aria-label={`Speed ${formatSpeed(stats.globalBps)}. ${limitText}. Change the limit`}
  {disabled}
  onpointerdown={() => (menuWasOpen = menuAt !== null)}
  onclick={openMenu}
>
  <SpeedSparkline {samples} width={96} height={28} />
  <span class="reading">
    <span class="speed">{active ? formatSpeed(stats.globalBps) : "0 KB/s"}</span>
    <span class="sub">{limitText}</span>
  </span>
</button>

{#if menuAt}
  <Menu {...menuAt} label="Speed limit" {items} above onClose={() => (menuAt = null)} />
{/if}

<style>
  .meter {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-3);
    height: 42px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: inherit;
    text-align: left;
    white-space: nowrap;
    cursor: pointer;
  }
  .meter:hover:not(:disabled) {
    background: var(--deck-hover);
  }
  .meter:disabled {
    cursor: default;
  }
  .meter:focus-visible {
    outline-offset: -2px;
  }
  .reading {
    display: flex;
    flex-direction: column;
    min-width: 96px;
    line-height: 16px;
  }
  .speed {
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    font-variant-numeric: tabular-nums;
    letter-spacing: -0.01em;
    line-height: 18px;
  }
  .sub {
    color: var(--deck-muted);
    font-size: var(--fs-xs);
  }
</style>
