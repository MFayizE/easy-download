<script lang="ts">
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
  import type { Workspace } from "./store.svelte";

  /** What stands in place of a list without a row, and the way out of it. */
  let { ws, onAdd }: { ws: Workspace; onAdd: () => void } = $props();

  let narrowed = $derived(ws.query.trim() !== "" || ws.filter !== "all" || ws.category !== null);

  function showAll() {
    ws.setQuery("");
    ws.filter = "all";
    ws.category = null;
  }
</script>

<div class="empty">
  {#if ws.loadError}
    <h2>The list could not be loaded</h2>
    <p role="alert">{ws.loadError}</p>
    <button type="button" class="btn" data-focus-fallback onclick={() => void ws.resync()}>
      <Icon name="refresh" size={16} /> Try again
    </button>
  {:else if !ws.loaded}
    <p role="status">Loading downloads…</p>
  {:else if narrowed}
    <h2>Nothing found</h2>
    <p>{ws.query.trim() ? "No downloads match your search." : "There is no download of this kind."}</p>
    <button type="button" class="btn" data-focus-fallback onclick={showAll}>Show all downloads</button>
  {:else}
    <div class="art" aria-hidden="true"><span><BrandMark size={72} /></span><i></i></div>
    <h2>The deck is empty</h2>
    {#if ws.canControl}
      <p>Add a link, and this server downloads it.</p>
      <button type="button" class="btn primary" data-focus-fallback onclick={onAdd}>
        <Icon name="plus" size={16} /> Add download
      </button>
    {:else}
      <p>Downloads of this server appear here.</p>
    {/if}
  {/if}
</div>

<style>
  .empty {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: safe center;
    min-height: 0;
    padding: var(--sp-5) var(--sp-4);
    background: var(--bg-surface);
    text-align: center;
    overflow-y: auto;
  }
  .art {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    margin-bottom: var(--sp-4);
  }
  .art span {
    opacity: 0.22;
  }
  .art i {
    width: 132px;
    height: 8px;
    border-radius: 4px;
    background: var(--line-hairline);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-bold);
    letter-spacing: -0.015em;
    line-height: 28px;
  }
  p {
    margin: var(--sp-1) 0 var(--sp-4);
    color: var(--text-secondary);
    line-height: 1.5;
  }
</style>
