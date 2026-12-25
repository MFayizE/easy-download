<script lang="ts">
  import { api } from "./api";
  import Icon from "./brand/Icon.svelte";
  import SpeedSparkline from "./components/shell/SpeedSparkline.svelte";
  import type { LinkStatus } from "./events";
  import { formatSpeed } from "./format";
  import type { Workspace } from "./store.svelte";

  /** The base plate of the page: how fast it goes, and the two commands for everything. */
  let { ws }: { ws: Workspace } = $props();

  const LINK: Record<LinkStatus, string> = {
    live: "Live",
    connecting: "Connecting…",
    reconnecting: "Reconnecting…",
    closed: "Not connected",
  };
  /** One sample for each second, for a graph of the last minute. */
  const SAMPLES = 60;

  let active = $derived(ws.count("active"));
  let queued = $derived(ws.count("queued"));
  let activity = $derived(
    [active > 0 && `${active} downloading`, queued > 0 && `${queued} queued`]
      .filter(Boolean)
      .join(", ") || "Nothing to download",
  );

  let samples = $state.raw<number[]>([]);
  $effect(() => {
    if (active === 0) {
      samples = [];
      return;
    }
    const timer = setInterval(() => {
      samples = [...samples.slice(1 - SAMPLES), ws.globalBps];
    }, 1000);
    return () => clearInterval(timer);
  });
</script>

<footer class="deck">
  <span class="graph"><SpeedSparkline {samples} width={96} height={28} /></span>
  <span class="reading">
    <span class="speed">{active > 0 ? formatSpeed(ws.globalBps).replace("—", "0 KB/s") : "0 KB/s"}</span>
    <span class="sub">{activity}</span>
  </span>
  <span class={`link ${ws.link}`} role="status" aria-label={`Live updates: ${ws.link}`}>
    <i></i><span class="text">{LINK[ws.link]}</span>
  </span>
  {#if ws.canControl}
    <div class="right">
      {#if ws.count("paused") > 0}
        <button
          type="button"
          aria-label="Resume all"
          title="Resume all"
          onclick={() => void ws.act(() => api.resumeAll(), "Resumed all paused downloads.")}
        >
          <Icon name="play" size={16} /><span class="wide">Resume all</span>
        </button>
      {/if}
      {#if active + queued > 0}
        <button
          type="button"
          aria-label="Pause all"
          title="Pause all"
          onclick={() => void ws.act(() => api.pauseAll(), "Paused all active downloads.")}
        >
          <Icon name="pause" size={16} /><span class="wide">Pause all</span>
        </button>
      {/if}
    </div>
  {/if}
</footer>

<style>
  .deck {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-4);
    height: var(--deck-h);
    padding: 0 var(--sp-3) 0 var(--sp-4);
    /* Visible only in forced colours, where every surface has the same colour. */
    border-top: var(--hairline) solid transparent;
    background: var(--deck-bg);
    color: var(--deck-text);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    white-space: nowrap;
    --focus-ring: var(--deck-accent);
    --spark: var(--deck-accent);
  }
  .reading {
    display: flex;
    flex-direction: column;
    min-width: 0;
    line-height: 16px;
    font-variant-numeric: tabular-nums;
  }
  .speed {
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
    line-height: 18px;
  }
  .sub {
    color: var(--deck-muted);
    font-size: var(--fs-xs);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .link {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    color: var(--deck-muted);
  }
  .link i {
    width: 7px;
    height: 7px;
    border: 1.5px solid currentColor;
    border-radius: 50%;
  }
  .link.live i {
    background: currentColor;
  }
  .link:not(.live) {
    color: var(--deck-warning);
  }
  .right {
    display: flex;
    gap: var(--sp-1);
    margin-left: auto;
  }
  button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    min-width: 36px;
    height: 36px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  button:hover {
    background: var(--deck-hover);
  }
  button:focus-visible {
    outline-offset: -2px;
  }
  @media (max-width: 719px) {
    .deck {
      height: calc(var(--deck-h) + env(safe-area-inset-bottom));
      padding-bottom: env(safe-area-inset-bottom);
    }
    :is(.graph, .wide, .live .text) {
      display: none;
    }
    button {
      min-width: 44px;
      height: 44px;
    }
  }
</style>
