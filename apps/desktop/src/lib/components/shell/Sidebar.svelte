<script lang="ts">
  import BrandMark from "../../brand/BrandMark.svelte";
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import type { Deck } from "../../deck.svelte";
  import type { Preferences } from "../../preferences.svelte";
  import { FILTERS } from "../../filters";
  import { keysHere } from "../../shortcuts";

  let {
    deck,
    prefs,
    onOpenSettings,
  }: { deck: Deck; prefs: Preferences; onOpenSettings: () => void } = $props();

  const shown = $derived(
    FILTERS.filter((f) => !f.rare || deck.count(f.id) > 0 || deck.filter === f.id),
  );
  const collapsed = $derived(prefs.sidebarCollapsed);
  const categories = $derived(
    Object.entries(deck.stats.countsByCategory).sort((a, b) => a[0].localeCompare(b[0])),
  );
</script>

{#snippet entry(label: string, icon: IconName, title: string | undefined, run: () => void)}
  <button type="button" class="item" aria-label={collapsed ? label : undefined} {title} onclick={run}>
    <Icon name={icon} size={16} />
    {#if !collapsed}<span class="name">{label}</span>{/if}
  </button>
{/snippet}

<nav class="sidebar" class:collapsed aria-label="Downloads by state and type">
  <div class="brand"><BrandMark wordmark={!collapsed} size={22} /></div>

  <div class="scroll">
    <div class="group">
      {#each shown as f (f.id)}
        {@const active = deck.filter === f.id && !deck.searching}
        {@const count = deck.count(f.id)}
        <button
          type="button"
          class="item"
          class:warn={f.rare && f.id !== "Cancelled" && count > 0}
          aria-current={active ? "page" : undefined}
          aria-label={collapsed ? `${f.label}, ${count}` : undefined}
          title={collapsed ? `${f.label} (${count})` : undefined}
          onclick={() => deck.setFilter(f.id)}
        >
          <Icon name={f.icon} size={16} />
          {#if !collapsed}
            <span class="name">{f.label}</span>
            {#if count > 0}<span class="num count">{count.toLocaleString()}</span>{/if}
          {/if}
        </button>
      {/each}
    </div>

    {#if !collapsed && categories.length > 0}
      <div class="group" role="group" aria-labelledby="types-label">
        <div class="label" id="types-label">Types</div>
        {#each categories as [category, count] (category)}
          <button
            type="button"
            class="item type"
            aria-pressed={deck.categories.includes(category)}
            title={keysHere("Ctrl+click to choose several")}
            onclick={(e) => deck.toggleCategory(category, e.ctrlKey || e.metaKey)}
          >
            <span class="name ellipsis">{category}</span>
            <span class="num count">{count.toLocaleString()}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>

  <div class="group foot">
    {@render entry("Settings", "settings", keysHere("Settings (Ctrl+,)"), onOpenSettings)}
    {@render entry(
      collapsed ? "Expand sidebar" : "Collapse sidebar",
      "sidebar",
      keysHere("Ctrl+B"),
      () => prefs.update({ sidebarCollapsed: !collapsed }),
    )}
  </div>
</nav>

<style>
  .sidebar {
    display: flex;
    flex-direction: column;
    flex: none;
    width: var(--sidebar-w);
    background: var(--bg-app);
  }
  .sidebar.collapsed {
    width: var(--sidebar-rail-w);
  }
  .brand {
    display: flex;
    align-items: center;
    flex: none;
    height: var(--topbar-h);
    padding: 0 18px;
  }
  .collapsed .brand {
    justify-content: center;
    padding: 0;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }
  .group {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: var(--sp-1) var(--sp-2);
  }
  .group + .group {
    margin-top: var(--sp-3);
  }
  .label {
    padding: 0 10px 4px;
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .item {
    display: flex;
    flex: none;
    align-items: center;
    gap: 10px;
    height: 30px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    text-align: left;
    cursor: pointer;
  }
  .item > :global(.icon) {
    color: var(--text-muted);
  }
  .item.type {
    height: 28px;
  }
  .collapsed .item {
    justify-content: center;
    padding: 0;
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
  .item.warn > :global(.icon),
  .item.warn .count {
    color: var(--status-warning);
  }
  .item:focus-visible {
    outline-offset: -2px;
  }
  .name {
    flex: 1;
    min-width: 0;
  }
  /* The rules of a user can name a type in small letters. */
  .type .name::first-letter {
    text-transform: uppercase;
  }
  .count {
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .foot {
    padding-block: var(--sp-2);
  }
</style>
