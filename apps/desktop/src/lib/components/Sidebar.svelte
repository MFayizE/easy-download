<script lang="ts">
  import BrandMark from "../brand/BrandMark.svelte";
  import Icon from "../brand/Icon.svelte";
  import type { IconName } from "../brand/icons";
  import type { Deck } from "../deck.svelte";
  import type { Preferences } from "../preferences.svelte";
  import type { PortableStatus, QueueFilter } from "../types";

  let {
    deck,
    prefs,
    portable,
    onRetry,
  }: {
    deck: Deck;
    prefs: Preferences;
    /** Set in portable mode only. */
    portable: PortableStatus | null;
    onRetry: () => void;
  } = $props();

  const FILTERS: { id: QueueFilter; label: string; icon: IconName }[] = [
    { id: "All", label: "All", icon: "layers" },
    { id: "Active", label: "Active", icon: "download" },
    { id: "Queued", label: "Queued", icon: "clock" },
    { id: "Paused", label: "Paused", icon: "pause" },
    { id: "AwaitingRefresh", label: "Awaiting Refresh", icon: "refresh" },
    { id: "Completed", label: "Completed", icon: "check" },
    { id: "Failed", label: "Failed", icon: "alert" },
  ];

  const collapsed = $derived(prefs.sidebarCollapsed);
  const connection = $derived(deck.connection);
  const categories = $derived(
    Object.entries(deck.stats.countsByCategory).sort((a, b) => a[0].localeCompare(b[0])),
  );
</script>

<nav class="sidebar" class:collapsed aria-label="Queue filters and categories">
  <div class="top">
    {#if !collapsed}
      <span class="brand"><BrandMark wordmark size={22} /></span>
    {/if}
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
      title="Toggle sidebar (Ctrl+B)"
      onclick={() => prefs.update({ sidebarCollapsed: !collapsed })}
    >
      <Icon name="sidebar" size={16} />
    </button>
  </div>

  <div class="group">
    {#if !collapsed}<div class="label">Queue</div>{/if}
    {#each FILTERS as f (f.id)}
      {@const active = deck.filter === f.id && !deck.searching}
      {@const count = deck.count(f.id)}
      <button
        type="button"
        class="item"
        class:active
        class:warn={f.id === "AwaitingRefresh" && count > 0}
        aria-current={active ? "true" : undefined}
        title={collapsed ? `${f.label} (${count})` : undefined}
        onclick={() => deck.setFilter(f.id)}
      >
        <Icon name={f.icon} size={16} />
        <span class={collapsed ? "sr-only" : "item-label"}>{f.label}</span>
        {#if !collapsed}<span class="num count">{count.toLocaleString()}</span>{/if}
      </button>
    {/each}
  </div>

  {#if !collapsed && categories.length > 0}
    <div class="group">
      <div class="label">Categories</div>
      <div class="chips">
        {#each categories as [category, count] (category)}
          <button
            type="button"
            class="chip"
            aria-pressed={deck.categories.has(category)}
            title="Ctrl+click to choose several"
            onclick={(e) => deck.toggleCategory(category, e.ctrlKey || e.metaKey)}
          >
            <span class="ellipsis">{category}</span>
            <span class="num count">{count.toLocaleString()}</span>
          </button>
        {/each}
      </div>
    </div>
  {/if}

  <div class="footer">
    {#if connection.state === "disconnected"}
      <button type="button" class="pill err" title={connection.reason} onclick={onRetry}>
        <Icon name="alert" size={16} />
        <span class:sr-only={collapsed}>Disconnected — Retry</span>
      </button>
    {:else}
      <div
        class={connection.state === "connected" ? "pill ok" : "pill"}
        title={connection.state === "connected" ? `Daemon v${connection.daemonVersion}` : undefined}
      >
        <Icon name={connection.state === "connected" ? "check-circle" : "clock"} size={16} />
        <span class:sr-only={collapsed}>
          {connection.state === "connected" ? "Connected" : "Starting…"}
        </span>
      </div>
    {/if}
    {#if portable && !collapsed}
      <span class="badge" title={portable.dataDir ?? "Portable mode"}>Portable</span>
    {/if}
  </div>
</nav>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    flex-shrink: 0;
    width: var(--sidebar-w);
    border-right: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
    transition: width var(--t-ui) ease-out;
  }
  .sidebar.collapsed {
    width: var(--sidebar-rail-w);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    height: var(--toolbar-h);
    padding: 0 var(--sp-2) 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .collapsed .top {
    justify-content: center;
    padding: 0;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-2);
  }
  .label {
    padding: var(--sp-1) var(--sp-2);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
  }
  .item {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 28px;
    padding: 0 var(--sp-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .collapsed .item {
    justify-content: center;
    padding: 0;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.active {
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .item.warn {
    color: var(--status-warning);
  }
  .item-label {
    flex: 1;
  }
  .count {
    color: var(--text-secondary);
    font-size: var(--fs-xs);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
    padding: 0 var(--sp-2);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    max-width: 100%;
    min-height: 24px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: 12px;
    background: var(--bg-surface);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .chip:hover {
    background: var(--bg-hover);
  }
  .chip[aria-pressed="true"] {
    border-color: var(--accent);
    background: var(--bg-selected);
  }
  .footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin-top: auto;
    padding: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 24px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: 12px;
    background: var(--bg-surface);
    color: var(--status-info);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .collapsed .pill {
    padding: 0 3px;
  }
  .pill.ok {
    color: var(--status-success);
  }
  .pill.err {
    color: var(--status-danger);
    cursor: pointer;
  }
</style>
