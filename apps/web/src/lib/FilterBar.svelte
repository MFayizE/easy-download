<script lang="ts">
  import Icon from "./brand/Icon.svelte";
  import { FILTERS } from "./filters";
  import type { Workspace } from "./store.svelte";

  let { ws }: { ws: Workspace } = $props();

  let types = $derived(
    Object.entries(ws.stats?.counts_by_category ?? {}).sort((a, b) => a[0].localeCompare(b[0])),
  );

  /** On a phone, half of the chosen entry may be outside the strip. */
  function choose(e: MouseEvent & { currentTarget: HTMLElement }, run: () => void) {
    run();
    e.currentTarget.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }
</script>

<!-- One list for both layouts: a sidebar, and below 720 px a strip that scrolls sideways. -->
<nav class="filters" aria-label="Filters">
  <ul aria-label="States">
    {#each FILTERS as f (f.id)}
      {@const count = ws.count(f.id)}
      <li>
        <button
          type="button"
          class="item"
          aria-current={ws.filter === f.id ? "true" : undefined}
          onclick={(e) => choose(e, () => (ws.filter = f.id))}
        >
          <Icon name={f.icon} size={16} />
          <span class="name">{f.label}</span>
          <span class="num count">{count > 0 ? count.toLocaleString() : ""}</span>
        </button>
      </li>
    {/each}
  </ul>
  {#if types.length > 0}
    <h2>Types</h2>
    <ul class="types" aria-label="Types">
      {#each types as [type, count] (type)}
        {@const on = ws.category === type}
        <li>
          <button
            type="button"
            class="item"
            aria-pressed={on}
            onclick={(e) => choose(e, () => (ws.category = on ? null : type))}
          >
            <span class="name">{type}</span>
            <span class="num count">{count.toLocaleString()}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</nav>

<style>
  .filters {
    flex: 1;
    min-height: 0;
    padding: var(--sp-1) var(--sp-2);
    overflow-y: auto;
  }
  h2 {
    margin: var(--sp-4) 10px 4px;
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  ul {
    display: flex;
    flex-direction: column;
    gap: 1px;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .item {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    text-align: left;
    white-space: nowrap;
    cursor: pointer;
  }
  .item > :global(.icon) {
    color: var(--text-muted);
  }
  .item:hover {
    background: var(--bg-subtle);
    color: var(--text-primary);
  }
  .item:is([aria-current], [aria-pressed="true"]) {
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .item[aria-current] > :global(.icon) {
    color: var(--accent);
  }
  .item:focus-visible {
    outline-offset: -2px;
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .types .name::first-letter {
    text-transform: uppercase;
  }
  .count {
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  @media (pointer: coarse) {
    .item {
      height: 40px;
    }
  }
  @media (max-width: 719px) {
    .filters {
      display: flex;
      flex: none;
      align-items: center;
      gap: var(--sp-1);
      padding: 0 var(--sp-3) var(--sp-2);
      overflow: auto hidden;
      overscroll-behavior-x: contain;
      scrollbar-width: none;
      scroll-padding-inline: var(--sp-3);
    }
    ul {
      flex-direction: row;
      gap: var(--sp-1);
    }
    .types {
      padding-left: var(--sp-1);
      border-left: var(--hairline) solid var(--line-control);
    }
    h2 {
      display: none;
    }
    .item {
      gap: 6px;
      height: 36px;
    }
  }
</style>
