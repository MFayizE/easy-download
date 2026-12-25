<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { Deck } from "../../deck.svelte";
  import { ADDED_SINCE, filterOf, MIN_SIZES, type AddedSince } from "../../filters";
  import { commandsFor, type CommandId, type RowActions } from "../../rowActions";
  import { keysHere } from "../../shortcuts";

  let {
    deck,
    actions,
    detailsOpen,
    onToggleDetails,
  }: {
    deck: Deck;
    actions: RowActions;
    detailsOpen: boolean;
    onToggleDetails: () => void;
  } = $props();

  const title = $derived.by(() => {
    if (deck.searching) return "Search results";
    const state = filterOf(deck.filter).label;
    const types = [...deck.categories];
    if (types.length === 0) return state;
    const named = types.map((t) => t.charAt(0).toUpperCase() + t.slice(1)).join(", ");
    return deck.filter === "All" ? named : `${named}, ${state.toLowerCase()}`;
  });

  const rows = $derived(deck.selectedIds.flatMap((id) => deck.rowMap.get(id) ?? []));
  /** What the bar has room for. The menu of the list has the rest. */
  const IN_BAR: readonly CommandId[] = ["resume", "pause", "reveal", "extract", "handOff", "remove"];
  const commands = $derived(
    commandsFor(rows, deck.selectedIds, actions, deck).filter(
      ({ id }) => IN_BAR.includes(id) && (id !== "reveal" || rows.length === 1),
    ),
  );
</script>

<div class="viewbar">
  {#if deck.selectedIds.length > 0}
    <div class="part" role="group" aria-label="Selected downloads">
      <span class="count" role="status">{deck.selectedIds.length.toLocaleString()} selected</span>
      <!-- By position: "Pause" turns into "Resume" and keeps the focus. -->
      {#each commands as { label, icon, run }, i (i)}
        <button type="button" class="btn ghost small" title={label} onclick={run}>
          {#if icon}<Icon name={icon} size={16} />{/if}
          <span class="text">{label}</span>
        </button>
      {/each}
    </div>
    <button
      type="button"
      class="btn ghost icon-only small end"
      aria-label="Clear the selection"
      title="Clear the selection"
      onclick={() => deck.clearSelection()}
    >
      <Icon name="close" size={16} />
    </button>
  {:else}
    <h1>{title}</h1>
    <span class="total num" role="status">{deck.shownCount}</span>
    <div class="part end">
      <select
        class="quiet"
        class:on={deck.addedSince !== "any"}
        aria-label="Added"
        value={deck.addedSince}
        onchange={(e) => deck.narrow({ addedSince: e.currentTarget.value as AddedSince })}
      >
        {#each ADDED_SINCE as { id, label } (id)}<option value={id}>{label}</option>{/each}
      </select>
      <select
        class="quiet"
        class:on={deck.minBytes > 0}
        aria-label="Size"
        value={String(deck.minBytes)}
        onchange={(e) => deck.narrow({ minBytes: Number(e.currentTarget.value) })}
      >
        {#each MIN_SIZES as { bytes, label } (bytes)}<option value={String(bytes)}>{label}</option>{/each}
      </select>
    </div>
  {/if}
  <button
    type="button"
    class="btn ghost icon-only small"
    aria-label="Details"
    aria-pressed={detailsOpen}
    title={keysHere("Details (Ctrl+I)")}
    onclick={onToggleDetails}
  >
    <Icon name="info" size={16} />
  </button>
</div>

<style>
  .viewbar {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-2);
    height: var(--viewbar-h);
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
    container: viewbar / inline-size;
  }
  h1 {
    margin: 0 0 0 var(--sp-1);
    overflow: hidden;
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .total {
    color: var(--text-muted);
    font-size: var(--fs-sm);
  }
  .part {
    display: flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
  }
  .end {
    margin-left: auto;
  }
  .count {
    margin: 0 var(--sp-2) 0 var(--sp-1);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .quiet {
    height: var(--control-h-small);
    padding: 0 4px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
  }
  .quiet:hover {
    background: var(--bg-subtle);
  }
  .quiet.on {
    background: var(--accent-subtle);
    color: var(--accent-hover);
  }
  .quiet :global(option) {
    background: var(--bg-surface);
    color: var(--text-primary);
  }
  @container viewbar (max-width: 700px) {
    .part .text {
      display: none;
    }
  }
</style>
