<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import type { BrowserLinks } from "../../browserLinks.svelte";
  import { listNames } from "../../browsers";
  import type { Deck } from "../../deck.svelte";
  import { formatBytes } from "../../format";
  import type { Helpers } from "../../helpers.svelte";
  import type { SettingsTarget } from "../../settingsIndex";
  import { keysHere } from "../../shortcuts";
  import type { DiskSpaceView, SessionPowerAction } from "../../types";
  import Menu, { type MenuItem } from "../Menu.svelte";
  import SpeedMeter from "./SpeedMeter.svelte";

  let {
    deck,
    portable,
    diskSpace,
    links,
    helpers,
    powerAction,
    onPowerAction,
    onSetSpeedLimit,
    onOpenLimits,
    onOpenSettings,
  }: {
    deck: Deck;
    portable: boolean;
    diskSpace: DiskSpaceView | null;
    links: BrowserLinks;
    helpers: Helpers;
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
    onSetSpeedLimit: (maxBps: number | null) => void;
    onOpenLimits: () => void;
    onOpenSettings: (at: SettingsTarget) => void;
  } = $props();

  const POWER: Record<SessionPowerAction, string> = {
    none: "Do nothing",
    sleep: "Sleep",
    shutdown: "Shut down",
  };

  const stats = $derived(deck.stats);
  const waiting = $derived(deck.count("Queued"));
  const paused = $derived(deck.count("Paused"));
  const active = $derived(deck.count("Active"));
  const connected = $derived(deck.connection.state === "connected");

  const activity = $derived.by(() => {
    if (deck.connection.state === "disconnected") return "Not running";
    if (!connected) return "Starting…";
    const parts = [
      active > 0 && `${active.toLocaleString()} downloading`,
      waiting > 0 && `${waiting.toLocaleString()} queued`,
    ].filter(Boolean);
    return parts.length > 0 ? parts.join(", ") : "Nothing to download";
  });

  /** Which helpers work and which do not. */
  const helped = $derived({
    on: helpers.parts.filter((part) => part.ready).map((part) => part.label),
    off: helpers.parts.filter((part) => !part.ready).map((part) => part.label),
  });

  let menu = $state<{ x: number; y: number; label: string; items: MenuItem[] } | null>(null);
  let menuWasOpen = false;

  function openMenu(
    e: MouseEvent & { currentTarget: HTMLElement },
    label: string,
    items: MenuItem[],
  ) {
    const { left, top } = e.currentTarget.getBoundingClientRect();
    menu = menuWasOpen ? null : { x: left, y: top - 6, label, items };
    menuWasOpen = false;
  }

  const powerItems = (): MenuItem[] =>
    (Object.keys(POWER) as SessionPowerAction[]).map((action) => ({
      label: POWER[action],
      checked: powerAction === action,
      run: () => onPowerAction(action),
    }));
</script>

{#snippet all(label: string, icon: IconName, keys: string, run: () => void)}
  <button type="button" class="key strong" aria-label={label} title={keysHere(keys)} onclick={run}>
    <Icon name={icon} size={16} />
    <span class="wide">{label}</span>
  </button>
{/snippet}

{#snippet parts(
  icon: IconName,
  what: string,
  works: string,
  { on, off }: { on: string[]; off: string[] },
  at: SettingsTarget,
)}
  {#if on.length + off.length > 0}
    {@const details = [
      on.length > 0 && `${works}: ${listNames(on)}.`,
      off.length > 0 && `Not ${works.toLowerCase()}: ${listNames(off)}.`,
    ]
      .filter(Boolean)
      .join(" ")}
    <button
      type="button"
      class="key parts"
      aria-label={`${what}. ${details} Open the settings`}
      title={details}
      onclick={() => onOpenSettings(at)}
    >
      <Icon name={icon} size={16} />
      <span class="wide">{what}</span>
      {#if on.length > 0}<span class="count on">{on.length}</span>{/if}
      {#if off.length > 0}<span class="count">{off.length}</span>{/if}
    </button>
  {/if}
{/snippet}

<footer class="deck">
  <SpeedMeter
    {stats}
    active={active > 0}
    disabled={!connected}
    {onSetSpeedLimit}
    {onOpenLimits}
  />

  <span class="activity" class:off={deck.connection.state === "disconnected"} role="status">
    {activity}
    {#if stats.meteredStatus === "metered"}
      <span class="flag" title="The current connection is metered">Metered</span>
    {/if}
  </span>
  {#if portable}<span class="flag wide">Portable</span>{/if}

  <div class="right">
    {@render parts("globe", "Browsers", "Connected", links.names, "extension")}
    {#if helpers.loading}
      <button type="button" class="key on" onclick={() => onOpenSettings("media-tools")}>
        <Icon name="download" size={16} />
        <span class="wide">Getting {helpers.loading.label}</span>
        {helpers.loading.percent === null ? "…" : `${helpers.loading.percent}%`}
      </button>
    {:else}
      {@render parts("video", "Helpers", "Ready", helped, "media-tools")}
    {/if}
    {#if diskSpace && diskSpace.availableBytes > 0}
      <span
        class="disk"
        class:low={diskSpace.lowSpace}
        title={`Free space for downloads (${diskSpace.fsKind})`}
      >
        <Icon name={diskSpace.lowSpace ? "alert" : "storage"} size={16} />
        {formatBytes(diskSpace.availableBytes)} free
      </span>
    {/if}
    {#if active + waiting > 0 || powerAction !== "none"}
      <button
        type="button"
        class="key"
        class:on={powerAction !== "none"}
        class:spare={powerAction === "none"}
        aria-haspopup="menu"
        onpointerdown={() => (menuWasOpen = menu !== null)}
        onclick={(e) => openMenu(e, "When all downloads are done", powerItems())}
      >
        When done: {POWER[powerAction].toLowerCase()}
      </button>
    {/if}
    {#if paused > 0}
      {@render all("Resume all", "play", "Ctrl+Shift+R", () => void deck.resumeAll())}
    {/if}
    {#if active + waiting > 0}
      {@render all("Pause all", "pause", "Ctrl+Shift+P", () => void deck.pauseAll())}
    {/if}
  </div>
</footer>

{#if menu}
  <Menu {...menu} above onClose={() => (menu = null)} />
{/if}

<style>
  .deck {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-4);
    height: var(--deck-h);
    padding: 0 var(--sp-3) 0 6px;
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
  button {
    display: inline-flex;
    align-items: center;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: inherit;
    cursor: pointer;
  }
  button:hover {
    background: var(--deck-hover);
  }
  button:focus-visible {
    outline-offset: -2px;
  }
  .activity {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-2);
    color: var(--deck-muted);
    font-variant-numeric: tabular-nums;
  }
  .activity.off,
  .disk.low,
  .key.on {
    color: var(--deck-warning);
  }
  .flag {
    padding: 0 6px;
    border-radius: var(--radius-sm);
    background: var(--deck-hover);
    color: var(--deck-text);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    line-height: 18px;
  }
  .right {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    margin-left: auto;
  }
  .disk {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    margin-right: var(--sp-2);
    color: var(--deck-muted);
    font-variant-numeric: tabular-nums;
  }
  .key {
    gap: 6px;
    height: 32px;
    padding: 0 10px;
    color: var(--deck-muted);
    font-weight: var(--fw-semibold);
  }
  .key:hover {
    color: var(--deck-text);
  }
  .count {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-variant-numeric: tabular-nums;
  }
  .count::before {
    width: 7px;
    height: 7px;
    border: 1.5px solid var(--deck-warning);
    border-radius: 50%;
    content: "";
  }
  .count.on::before {
    border-color: var(--deck-success);
    background: var(--deck-success);
  }
  .key.strong {
    color: var(--deck-text);
  }
  @media (max-width: 1240px) {
    .deck .spare {
      display: none;
    }
  }
  @media (max-width: 1080px) {
    .deck {
      gap: var(--sp-2);
    }
    .deck .wide {
      display: none;
    }
  }
  @media (max-width: 800px) {
    .key,
    .deck > :global(.meter) {
      padding: 0 6px;
    }
    .deck > :global(.meter > :first-child) {
      display: none;
    }
  }
</style>
