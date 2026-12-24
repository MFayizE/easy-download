<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import type { IconName } from "../brand/icons";
  import type { Deck } from "../deck.svelte";
  import type { Preferences } from "../preferences.svelte";
  import type { RowActions } from "../rowActions";
  import { canHandOff, canPause, canResume } from "../rowState";
  import { keysHere } from "../shortcuts";

  let {
    deck,
    prefs,
    actions,
    searchInput = $bindable(null),
    onAdd,
    onOpenPalette,
    onToggleBasket,
  }: {
    deck: Deck;
    prefs: Preferences;
    actions: RowActions;
    searchInput?: HTMLInputElement | null;
    onAdd: () => void;
    onOpenPalette: () => void;
    onToggleBasket: () => void;
  } = $props();

  const rows = $derived(deck.selectedIds.flatMap((id) => deck.rowMap.get(id) ?? []));
  const resumable = $derived(rows.filter(canResume).map((r) => r.id));
  const pausable = $derived(rows.filter(canPause).map((r) => r.id));
  const sendable = $derived(rows.filter(canHandOff));
</script>

{#snippet button(label: string, icon: IconName, run: () => void, enabled = true)}
  <button type="button" class="btn" disabled={!enabled} title={label} onclick={run}>
    <Icon name={icon} size={16} />
    <span class="text">{label}</span>
  </button>
{/snippet}

{#snippet tool(label: string, icon: IconName, run: () => void, pressed?: boolean)}
  <button
    type="button"
    class="btn ghost icon-only"
    aria-label={label}
    aria-pressed={pressed}
    title={label}
    onclick={run}
  >
    <Icon name={icon} size={16} />
  </button>
{/snippet}

<header class="toolbar">
  <button type="button" class="btn primary" title="Add a download (Ctrl+N)" onclick={onAdd}>
    <Icon name="plus" size={16} />
    <span>Add</span>
  </button>

  {#if deck.selectedIds.length > 0}
    <div class="part" role="group" aria-label="Selected downloads">
      <span class="count"><span class="num">{deck.selectedIds.length}</span> selected</span>
      {@render button("Resume", "play", () => actions.resume(resumable), resumable.length > 0)}
      {@render button("Pause", "pause", () => actions.pause(pausable), pausable.length > 0)}
      {@render button("Send to another computer", "server", () => actions.handOff(sendable), sendable.length > 0)}
      {@render button("Remove from list", "trash", () => actions.remove(deck.selectedIds, false))}
    </div>
  {:else}
    <div class="part">
      {@render button("Pause all", "pause-circle", () => void deck.pauseAll(), !deck.isEmpty)}
      {@render button("Resume all", "play", () => void deck.resumeAll(), !deck.isEmpty)}
    </div>
  {/if}

  <div class="part right">
    <div class="search">
      <Icon name="search" size={16} />
      <input
        bind:this={searchInput}
        type="search"
        value={deck.query}
        placeholder="Search"
        title="Search the history (Ctrl+F)"
        aria-label="Search history"
        oninput={(e) => deck.setQuery(e.currentTarget.value)}
      />
    </div>
    <button
      type="button"
      class="palette"
      aria-label="Command palette"
      title="Command palette"
      onclick={onOpenPalette}
    >
      <kbd>{keysHere("Ctrl+K")}</kbd>
    </button>
    {@render tool("Drop basket", "pin", onToggleBasket, prefs.dropBasketEnabled)}
    {@render tool("Compact rows", "layers", () => prefs.toggleDensity(), prefs.density === "compact")}
    {@render tool(`Theme: ${prefs.theme}`, prefs.theme === "dark" ? "moon" : "sun", () =>
      prefs.cycleTheme(),
    )}
  </div>
</header>

<style>
  .toolbar {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    height: var(--toolbar-h);
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    position: relative;
    container: toolbar / inline-size;
  }
  .part {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
  }
  .right {
    flex: 1;
    justify-content: flex-end;
    min-width: 0;
  }
  .count {
    padding-right: var(--sp-1);
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    flex: 0 1 240px;
    min-width: 64px;
    height: 28px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-secondary);
  }
  .search:focus-within {
    outline: 2px solid var(--focus-ring);
    outline-offset: 1px;
  }
  .search input {
    flex: 1;
    min-width: 0;
    border: 0;
    outline: 0;
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-sm);
  }
  .search input::placeholder {
    color: var(--text-muted);
    opacity: 1;
  }
  .palette {
    display: flex;
    align-items: center;
    height: 28px;
    padding: 0 var(--sp-1);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    white-space: nowrap;
    cursor: pointer;
  }
  .palette:hover {
    background: var(--bg-hover);
  }
  @container toolbar (max-width: 780px) {
    .text,
    .count {
      display: none;
    }
  }
  /* With no room to type in, the search covers the bar while it has the focus. */
  @container toolbar (max-width: 560px) {
    .search:focus-within {
      position: absolute;
      inset-inline: var(--sp-3);
      z-index: 1;
    }
  }
</style>
