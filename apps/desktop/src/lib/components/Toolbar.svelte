<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import type { Deck } from "../deck.svelte";
  import type { Preferences } from "../preferences.svelte";

  let {
    deck,
    prefs,
    searchInput = $bindable(null),
    onAdd,
    onOpenPalette,
    onOpenSettings,
    onToggleBasket,
  }: {
    deck: Deck;
    prefs: Preferences;
    searchInput?: HTMLInputElement | null;
    onAdd: () => void;
    onOpenPalette: () => void;
    onOpenSettings: () => void;
    onToggleBasket: () => void;
  } = $props();
</script>

<header class="toolbar">
  <div class="part">
    <button type="button" class="btn primary" onclick={onAdd}>
      <Icon name="plus" size={16} />
      <span>Add</span>
    </button>
    <button type="button" class="btn" onclick={() => void deck.resume(deck.targets())}>
      <Icon name="play" size={16} />
      <span>Resume</span>
    </button>
    <button type="button" class="btn" onclick={() => void deck.pause(deck.targets())}>
      <Icon name="pause" size={16} />
      <span>Pause</span>
    </button>
    <button type="button" class="btn" onclick={() => void deck.pauseAll()}>
      <Icon name="pause-circle" size={16} />
      <span>Pause all</span>
    </button>
  </div>

  <div class="part">
    <div class="search">
      <Icon name="search" size={16} />
      <input
        bind:this={searchInput}
        type="search"
        value={deck.query}
        placeholder="Search history (Ctrl+F)"
        aria-label="Search history"
        oninput={(e) => deck.setQuery(e.currentTarget.value)}
      />
    </div>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label="Command palette (Ctrl+K)"
      title="Command palette (Ctrl+K)"
      onclick={onOpenPalette}
    >
      <Icon name="command" size={16} />
    </button>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label={prefs.dropBasketEnabled ? "Hide drop basket" : "Show drop basket"}
      title="Toggle floating drop basket"
      onclick={onToggleBasket}
    >
      <Icon name="pin" size={16} />
    </button>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label={prefs.density === "compact"
        ? "Switch to default row density"
        : "Switch to compact row density"}
      title={`Row density: ${prefs.density}`}
      onclick={() => prefs.toggleDensity()}
    >
      <Icon name="layers" size={16} />
    </button>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label="Settings (Ctrl+,)"
      title="Settings (Ctrl+,)"
      onclick={onOpenSettings}
    >
      <Icon name="settings" size={16} />
    </button>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label={`Theme: ${prefs.theme}. Click to change.`}
      title={`Theme: ${prefs.theme}`}
      onclick={() => prefs.cycleTheme()}
    >
      <Icon name={prefs.theme === "dark" ? "moon" : "sun"} size={16} />
    </button>
  </div>
</header>

<style>
  .toolbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    height: var(--toolbar-h);
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
  }
  .part {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-width: 0;
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    flex: 1 1 220px;
    min-width: 0;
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
</style>
