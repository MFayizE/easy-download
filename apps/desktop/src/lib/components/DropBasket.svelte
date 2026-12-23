<script lang="ts">
  import BrandMark from "../brand/BrandMark.svelte";
  import Icon from "../brand/Icon.svelte";
  import { formatSpeed, formatStateLabel, stateTone } from "../format";
  import type { BasketItemView, CommandError } from "../types";

  let {
    items,
    globalBps,
    isWayland = false,
    onAddUrl,
    onClose,
  }: {
    items: readonly BasketItemView[];
    globalBps: number;
    isWayland?: boolean;
    onAddUrl: (url: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  let dragActive = $state(false);
  let statusMsg = $state<string | null>(null);
  let isError = $state(false);

  async function submitRaw(raw: string) {
    const trimmed = raw.trim();
    if (!trimmed) return;
    isError = false;
    statusMsg = null;
    try {
      await onAddUrl(trimmed);
      statusMsg = "Added to queue";
    } catch (err) {
      const ce = err as CommandError;
      isError = true;
      statusMsg = ce?.message ?? "Only http and https URLs are accepted.";
    }
  }

  function handleDrop(e: DragEvent) {
    e.preventDefault();
    dragActive = false;
    const raw =
      e.dataTransfer?.getData("text/uri-list") || e.dataTransfer?.getData("text/plain") || "";
    const firstLine = raw
      .split(/\r?\n/)
      .map((l) => l.trim())
      .find((l) => l && !l.startsWith("#"));
    if (firstLine) void submitRaw(firstLine);
  }

  function handlePaste(e: ClipboardEvent) {
    const text = e.clipboardData?.getData("text/plain") ?? "";
    if (text.trim()) void submitRaw(text);
  }
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === "Escape") onClose();
  }}
/>

<div
  class="basket"
  class:drag={dragActive}
  role="region"
  aria-label="Floating drop basket"
  ondragover={(e) => {
    e.preventDefault();
    dragActive = true;
  }}
  ondragleave={() => (dragActive = false)}
  ondrop={handleDrop}
  onpaste={handlePaste}
>
  <!-- The header moves the window. -->
  <header data-tauri-drag-region>
    <BrandMark size={16} />
    <span class="speed" data-tauri-drag-region>↓ {formatSpeed(globalBps)}</span>
    {#if isWayland}
      <span class="hint" title="On Wayland, other windows may cover this one">Wayland</span>
    {/if}
    <button type="button" aria-label="Close drop basket" title="Close (Esc)" onclick={onClose}>
      <Icon name="close" size={16} />
    </button>
  </header>

  {#if statusMsg}
    <p class:err={isError} role={isError ? "alert" : "status"} title={statusMsg}>{statusMsg}</p>
  {:else}
    <p>Drop or paste a web link</p>
  {/if}

  {#if items.length > 0}
    <ul>
      {#each items.slice(0, 5) as item (item.id)}
        <li>
          <span class="name" title={item.label}>{item.label}</span>
          <span class="state" data-tone={stateTone(item.state)}>{formatStateLabel(item.state)}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .basket {
    display: flex;
    flex-direction: column;
    width: 100%;
    height: 100%;
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-xs);
    line-height: 16px;
    overflow: hidden;
  }
  .basket.drag {
    border: 2px dashed var(--accent);
    background: var(--bg-selected);
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-2);
    height: 30px;
    padding: 0 3px 0 var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
    cursor: move;
    user-select: none;
  }
  /* A press on the symbol moves the window, too. */
  header :global(svg) {
    pointer-events: none;
  }
  .speed {
    flex: 1;
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    font-weight: var(--fw-semibold);
  }
  .hint {
    color: var(--text-secondary);
  }
  button {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 24px;
    height: 24px;
    padding: 0;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    cursor: pointer;
  }
  button:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
  p {
    flex: none;
    margin: 0;
    padding: 6px var(--sp-2) var(--sp-1);
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  p.err {
    color: var(--status-danger);
  }
  ul {
    margin: 0;
    padding: 0 var(--sp-2);
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    height: 24px;
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .state {
    flex: none;
    color: var(--text-secondary);
  }
  .state[data-tone="success"] {
    color: var(--status-success);
  }
  .state[data-tone="warning"] {
    color: var(--status-warning);
  }
  .state[data-tone="danger"] {
    color: var(--status-danger);
  }
  .state[data-tone="info"] {
    color: var(--status-info);
  }
</style>
