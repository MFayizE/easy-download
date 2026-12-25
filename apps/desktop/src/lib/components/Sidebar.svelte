<script lang="ts">
  import BrandMark from "../brand/BrandMark.svelte";
  import Icon from "../brand/Icon.svelte";
  import type { IconName } from "../brand/icons";
  import type { Deck } from "../deck.svelte";
  import type { Preferences } from "../preferences.svelte";
  import {
    formatQueueSchedule,
    isQueueActiveNow,
    loadNamedQueues,
    saveNamedQueues,
    type DownloadQueueSpec,
  } from "../queues.svelte";
  import type { PortableStatus, QueueFilter } from "../types";

  let {
    deck,
    prefs,
    portable,
    onRetry,
    onOpenSettings,
  }: {
    deck: Deck;
    prefs: Preferences;
    /** Set in portable mode only. */
    portable: PortableStatus | null;
    onRetry: () => void;
    onOpenSettings: () => void;
  } = $props();

  /** `rare`: shown only while there is something in it. */
  const FILTERS: { id: QueueFilter; label: string; icon: IconName; rare?: boolean }[] = [
    { id: "All", label: "All", icon: "layers" },
    { id: "Active", label: "Active", icon: "download" },
    { id: "Queued", label: "Queued", icon: "clock" },
    { id: "Paused", label: "Paused", icon: "pause" },
    { id: "Completed", label: "Completed", icon: "check" },
    { id: "Failed", label: "Failed", icon: "alert" },
    { id: "AwaitingRefresh", label: "Needs attention", icon: "refresh", rare: true },
    { id: "Cancelled", label: "Cancelled", icon: "ban", rare: true },
  ];
  const shown = $derived(
    FILTERS.filter((f) => !f.rare || deck.count(f.id) > 0 || deck.filter === f.id),
  );

  const collapsed = $derived(prefs.sidebarCollapsed);
  const connection = $derived(deck.connection);
  const categories = $derived(
    Object.entries(deck.stats.countsByCategory).sort((a, b) => a[0].localeCompare(b[0])),
  );

  let namedQueues = $state<DownloadQueueSpec[]>(loadNamedQueues());
  let addingQueue = $state(false);
  let newQueueName = $state("");

  function createQueue() {
    const trimmed = newQueueName.trim();
    if (!trimmed) return;
    const slug = trimmed
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "")
      .slice(0, 24);
    if (!slug || namedQueues.some((q) => q.id === slug)) return;
    namedQueues = [
      ...namedQueues,
      {
        id: slug,
        name: trimmed.slice(0, 40),
        maxConcurrent: 2,
        maxBps: null,
        scheduleStartHour: null,
        scheduleEndHour: null,
        enabled: true,
      },
    ];
    saveNamedQueues(namedQueues);
    newQueueName = "";
    addingQueue = false;
  }

  function toggleQueueEnabled(id: string) {
    if (id === "default") return;
    namedQueues = namedQueues.map((q) => (q.id === id ? { ...q, enabled: !q.enabled } : q));
    saveNamedQueues(namedQueues);
  }
</script>

<nav class="sidebar" class:collapsed aria-label="Queue filters and categories">
  <div class="top">
    <BrandMark wordmark={!collapsed} size={22} />
  </div>

  <div class="scroll">
    <div class="group">
      {#if !collapsed}<div class="label">Queue</div>{/if}
      {#each shown as f (f.id)}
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

    {#if !collapsed}
      <div class="group">
        <div class="label-row">
          <div class="label">Queues</div>
          <button
            type="button"
            class="mini-add"
            aria-label="New named queue"
            title="Create named queue"
            onclick={() => (addingQueue = !addingQueue)}
          >
            <Icon name="plus" size={14} />
          </button>
        </div>
        {#if addingQueue}
          <form
            class="new-queue"
            onsubmit={(e) => {
              e.preventDefault();
              createQueue();
            }}
          >
            <input
              type="text"
              class="input"
              placeholder="Queue name…"
              aria-label="New queue name"
              bind:value={newQueueName}
            />
            <button type="submit" class="btn primary small">Add</button>
          </form>
        {/if}
        {#each namedQueues as q (q.id)}
          {@const activeNow = isQueueActiveNow(q)}
          <button
            type="button"
            class="item queue-item"
            title={`${q.name} · ${formatQueueSchedule(q)} · Max ${q.maxConcurrent} concurrent`}
            onclick={() => toggleQueueEnabled(q.id)}
          >
            <span class="q-dot" class:on={activeNow}></span>
            <span class="item-label ellipsis">{q.name}</span>
            <span class="q-meta">{formatQueueSchedule(q)}</span>
          </button>
        {/each}
      </div>
    {/if}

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
              <span class="ellipsis category">{category}</span>
              <span class="num count">{count.toLocaleString()}</span>
            </button>
          {/each}
        </div>
      </div>
    {/if}

  </div>

  <div class="group foot">
    <button
      type="button"
      class="item"
      title={collapsed ? "Settings (Ctrl+,)" : "Ctrl+,"}
      onclick={onOpenSettings}
    >
      <Icon name="settings" size={16} />
      <span class={collapsed ? "sr-only" : "item-label"}>Settings</span>
    </button>
    <button
      type="button"
      class="item"
      aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
      title="Ctrl+B"
      onclick={() => prefs.update({ sidebarCollapsed: !collapsed })}
    >
      <Icon name="sidebar" size={16} />
      {#if !collapsed}<span class="item-label">Collapse</span>{/if}
    </button>
  </div>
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
  .category {
    text-transform: capitalize;
  }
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
    height: var(--toolbar-h);
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .collapsed .top {
    justify-content: center;
    padding: 0;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--sp-2) 0;
  }
  .foot {
    border-top: var(--hairline) solid var(--line-hairline);
    padding-top: var(--sp-2);
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--sp-1) var(--sp-2);
  }
  .group + .group {
    margin-top: var(--sp-2);
  }
  .label {
    padding: 6px 10px 4px;
    color: var(--text-muted);
    font-size: 10.5px;
    font-weight: var(--fw-bold);
    letter-spacing: 0.06em;
    text-transform: uppercase;
  }
  .label-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding-right: 6px;
  }
  .mini-add {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-muted);
    cursor: pointer;
  }
  .mini-add:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
  .new-queue {
    display: flex;
    gap: 4px;
    padding: 2px 6px 6px;
  }
  .new-queue .input {
    height: 26px;
    flex: 1;
    font-size: var(--fs-xs);
  }
  .queue-item {
    min-height: 28px;
  }
  .q-dot {
    width: 7px;
    height: 7px;
    border-radius: var(--radius-pill);
    background: var(--line-strong);
    flex-shrink: 0;
  }
  .q-dot.on {
    background: var(--status-success);
  }
  .q-meta {
    font-size: 10px;
    color: var(--text-muted);
    white-space: nowrap;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 32px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    text-align: left;
    cursor: pointer;
    transition:
      background-color var(--t-fast) ease,
      color var(--t-fast) ease;
  }
  .collapsed .item {
    justify-content: center;
    padding: 0;
  }
  .item:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
  .item.active {
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
    box-shadow: inset 3px 0 0 var(--accent);
  }
  .item.active > :global(.icon) {
    color: var(--accent);
  }
  .item.warn {
    color: var(--status-warning);
  }
  .item-label {
    flex: 1;
  }
  .count {
    padding: 1px 6px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .item.active .count {
    background: var(--bg-surface);
    color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 2px var(--sp-2);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    min-height: 26px;
    padding: 0 10px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-pill);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
    transition:
      background-color var(--t-fast) ease,
      border-color var(--t-fast) ease,
      color var(--t-fast) ease;
  }
  .chip:hover {
    background: var(--bg-hover);
    border-color: var(--line-control);
    color: var(--text-primary);
  }
  .chip[aria-pressed="true"] {
    border-color: var(--accent);
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .chip .count {
    padding: 0;
    background: transparent;
  }
  .footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-3) var(--sp-3);
  }
  .collapsed .footer {
    justify-content: center;
    padding: var(--sp-1) var(--sp-2) var(--sp-3);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 26px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-pill);
    background: var(--status-info-bg);
    color: var(--status-info);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
  }
  .collapsed .pill {
    padding: 0 5px;
  }
  .pill.ok {
    background: var(--status-success-bg);
    color: var(--status-success);
  }
  .pill.err {
    background: var(--status-danger-bg);
    color: var(--status-danger);
    cursor: pointer;
  }
</style>
