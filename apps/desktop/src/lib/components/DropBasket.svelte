<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import { formatSpeed, formatStateLabel } from "../format";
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

<div
  class="basket"
  class:drag={dragActive}
  role="region"
  aria-label="Floating drop basket"
  data-tauri-drag-region
  ondragover={(e) => {
    e.preventDefault();
    dragActive = true;
  }}
  ondragleave={() => (dragActive = false)}
  ondrop={handleDrop}
  onpaste={handlePaste}
>
  <div class="top" data-tauri-drag-region>
    <span class="speed num">↓ {formatSpeed(globalBps)}</span>
    {#if isWayland}
      <span class="wayland" title="Wayland compositors may restrict always-on-top windows">Wayland</span>
    {/if}
    <button type="button" class="close" aria-label="Close drop basket" onclick={onClose}><Icon name="close" size={16} /></button>
  </div>

  {#if statusMsg}
    <div class="msg" class:err={isError} role={isError ? "alert" : "status"}>{statusMsg}</div>
  {:else}
    <div class="drop-hint">Drop or paste an http(s) URL</div>
  {/if}

  {#if items.length > 0}
    <ul class="recent">
      {#each items.slice(0, 5) as item (item.id)}
        <li>
          <span class="label" title={item.label}>{item.label}</span>
          <span class="st">{formatStateLabel(item.state)}</span>
        </li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .basket {
    width: 100%;
    height: 100%;
    padding: 6px 8px;
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: var(--fs-xs);
    color: var(--text-primary);
    box-sizing: border-box;
    overflow: hidden;
  }
  .basket.drag {
    border-color: var(--accent);
    background: var(--bg-selected);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }
  .speed {
    font-weight: var(--fw-semibold);
  }
  .wayland {
    font-size: 10px;
    color: var(--text-muted);
  }
  .close {
    width: 20px;
    height: 20px;
    border: 0;
    background: transparent;
    color: var(--text-secondary);
    cursor: pointer;
    font-size: 14px;
    line-height: 1;
  }
  .drop-hint,
  .msg {
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .msg.err {
    color: var(--status-danger);
  }
  .recent {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 1px;
    overflow: hidden;
  }
  .recent li {
    display: flex;
    justify-content: space-between;
    gap: 6px;
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .st {
    color: var(--text-muted);
    white-space: nowrap;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
</style>
