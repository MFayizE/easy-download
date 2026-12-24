<script lang="ts">
  import Icon from "./brand/Icon.svelte";
  import type { IconName } from "./brand/icons";
  import type { StateFilter, Workspace } from "./store.svelte";

  let { ws }: { ws: Workspace } = $props();

  const FILTERS: { id: StateFilter; label: string; icon: IconName }[] = [
    { id: "all", label: "All", icon: "layers" },
    { id: "active", label: "Active", icon: "download" },
    { id: "queued", label: "Queued", icon: "clock" },
    { id: "paused", label: "Paused", icon: "pause" },
    { id: "completed", label: "Completed", icon: "check" },
    { id: "failed", label: "Failed", icon: "alert" },
  ];

  let categories = $derived(Object.entries(ws.stats?.counts_by_category ?? {}));

  /** On a phone, half of the chosen chip may be outside the strip. */
  function choose(e: MouseEvent & { currentTarget: HTMLElement }, run: () => void) {
    run();
    e.currentTarget.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }
</script>

<!-- One list for both layouts: a sidebar, and below 720 px a strip that scrolls sideways. -->
<nav class="filters" aria-label="Filters">
  <ul aria-label="Queue">
    {#each FILTERS as f (f.id)}
      {@const active = ws.filter === f.id}
      <li>
        <button type="button" class="item" class:active aria-current={active ? "true" : undefined} onclick={(e) => choose(e, () => (ws.filter = f.id))}>
          <Icon name={f.icon} size={16} />
          <span class="label">{f.label}</span>
          <span class="num count">{ws.count(f.id)}</span>
        </button>
      </li>
    {/each}
  </ul>
  {#if categories.length > 0}
    <h2>Categories</h2>
    <ul class="categories" aria-label="Categories">
      {#each categories as [category, n] (category)}
        {@const active = ws.category === category}
        <li>
          <button
            type="button"
            class="item"
            class:active
            aria-pressed={active}
            title={active ? "Show every category" : `Show only ${category}`}
            onclick={(e) => choose(e, () => (ws.category = active ? null : category))}
          >
            <span class="label category">{category}</span>
            <span class="num count">{n}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</nav>

<style>
  .filters {
    width: var(--sidebar-w);
    flex-shrink: 0;
    overflow-y: auto;
    padding: var(--sp-2);
    background: var(--bg-subtle);
    border-right: var(--hairline) solid var(--line-hairline);
  }
  h2 {
    margin: var(--sp-4) var(--sp-2) var(--sp-1);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
  }
  ul {
    display: flex;
    flex-direction: column;
    gap: 2px;
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    width: 100%;
    min-height: 32px;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 0 var(--sp-2);
    background: none;
    border: var(--hairline) solid transparent;
    border-radius: var(--radius-sm);
    cursor: pointer;
    text-align: left;
    white-space: nowrap;
  }
  .item:hover {
    background: var(--bg-hover);
  }
  .item.active {
    background: var(--bg-selected);
    border-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .label {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .category {
    text-transform: capitalize;
  }
  .count {
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  @media (pointer: coarse) {
    .item {
      min-height: 40px;
    }
  }
  @media (max-width: 719px) {
    .filters {
      width: 100%;
      display: flex;
      align-items: center;
      gap: var(--sp-2);
      padding: var(--sp-2) var(--sp-3);
      overflow: auto hidden;
      border-right: 0;
      border-bottom: var(--hairline) solid var(--line-hairline);
      overscroll-behavior-x: contain;
      scrollbar-width: none;
      scroll-padding-inline: var(--sp-3);
    }
    ul {
      flex-direction: row;
      gap: var(--sp-2);
    }
    .categories {
      padding-left: var(--sp-2);
      border-left: var(--hairline) solid var(--line-strong);
    }
    h2 {
      display: none;
    }
    .item {
      min-height: 40px;
      padding: 0 var(--sp-3);
      background: var(--bg-surface);
      border-color: var(--line-hairline);
      border-radius: 20px;
    }
    .item.active {
      background: var(--bg-selected);
      border-color: var(--accent);
    }
  }
</style>
