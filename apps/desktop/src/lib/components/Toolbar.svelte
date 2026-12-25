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
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    position: relative;
    container: toolbar / inline-size;
  }
  .part {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .right {
    flex: 1;
    justify-content: flex-end;
    min-width: 0;
  }
  .count {
    padding: 3px 10px;
    border-radius: var(--radius-pill);
    background: var(--accent-subtle);
    color: var(--accent);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    white-space: nowrap;
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    flex: 0 1 264px;
    min-width: 80px;
    height: 32px;
    padding: 0 10px;
    border: var(--hairline) solid var(--line-control);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    color: var(--text-muted);
    transition:
      background-color var(--t-fast) ease,
      border-color var(--t-fast) ease,
      box-shadow var(--t-fast) ease;
  }
  .search:hover {
    border-color: var(--line-strong);
  }
  .search:focus-within {
    background: var(--bg-surface);
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-ring);
    color: var(--accent);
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
    height: 32px;
    padding: 0 6px;
    border: var(--hairline) solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    white-space: nowrap;
    cursor: pointer;
    transition: background-color var(--t-fast) ease;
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
