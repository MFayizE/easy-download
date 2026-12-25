<script lang="ts">
  import { createVirtualizer } from "@tanstack/svelte-virtual";
  import { untrack } from "svelte";
  import { get } from "svelte/store";
  import Icon from "./brand/Icon.svelte";
  import { fileIcon, isTorrent } from "./fileKind";
  import { formatBytes, formatEta, formatSpeed, shortReason } from "./format";
  import { narrow } from "./media";
  import StatusCell from "./StatusCell.svelte";
  import type { Row } from "./types";

  let {
    rows,
    selectedId,
    onSelect,
  }: {
    rows: readonly Row[];
    selectedId: string | null;
    onSelect: (row: Row) => void;
  } = $props();

  // Two lines, and more room for a finger on a phone.
  let rowHeight = $derived(narrow.current ? 64 : 46);
  let gridEl = $state<HTMLDivElement | null>(null);
  let scrollEl = $state<HTMLDivElement | null>(null);

  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0,
    getScrollElement: () => scrollEl,
    estimateSize: () => 46,
    overscan: 10,
    initialRect: { width: 1000, height: 600 },
  });

  $effect(() => {
    const list = rows;
    const el = scrollEl;
    const height = rowHeight;
    untrack(() => {
      const v = get(virtualizer);
      v.setOptions({
        count: list.length,
        getScrollElement: () => el,
        estimateSize: () => height,
        overscan: 10,
        initialRect: { width: 1000, height: 600 },
        getItemKey: (i) => list[i]?.id ?? i,
      });
      v.measure();
    });
  });

  /** Why a download failed or waits; otherwise the server it comes from. */
  function below(row: Row): string {
    if (["Failed", "AwaitingRefresh"].includes(row.state) && row.error_message) {
      return shortReason(row.error_message);
    }
    const file = { url: row.original_url, category: row.category };
    if (isTorrent(file)) return "Torrent";
    return URL.canParse(row.original_url) ? new URL(row.original_url).host : row.original_url;
  }

  const speed = (row: Row) =>
    row.state === "Running" && row.speed_bps > 0 ? formatSpeed(row.speed_bps) : "";
  const timeLeft = (row: Row) =>
    row.state === "Running" && row.eta_secs !== null ? formatEta(row.eta_secs) : "";

  /** A row leaves the document when it is scrolled away, and would take the keyboard focus with it. */
  function select(row: Row) {
    gridEl?.focus({ preventScroll: true });
    onSelect(row);
  }

  function move(e: KeyboardEvent) {
    const at = rows.findIndex((r) => r.id === selectedId);
    const page = Math.max(1, Math.floor((scrollEl?.clientHeight ?? 0) / rowHeight) - 1);
    const to: Record<string, number> = {
      ArrowDown: at + 1,
      ArrowUp: at - 1,
      PageDown: at + page,
      PageUp: at - page,
      Home: 0,
      End: rows.length - 1,
    };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    const index = Math.max(0, Math.min(rows.length - 1, next));
    const row = rows[index];
    if (row) {
      select(row);
      get(virtualizer).scrollToIndex(index, { align: "auto" });
    }
  }
</script>

<div
  class="table"
  bind:this={gridEl}
  role="grid"
  aria-label="Downloads"
  aria-rowcount={rows.length}
  tabindex="0"
  data-focus-fallback
  onkeydown={move}
>
  <div class="head" role="row">
    <span role="columnheader" class="name">Name</span>
    <span role="columnheader" class="status">Status</span>
    <span role="columnheader" class="speed num">Speed</span>
    <span role="columnheader" class="left num">Time left</span>
    <span role="columnheader" class="size num">Size</span>
  </div>
  <div class="scroll" bind:this={scrollEl} role="rowgroup">
    <div class="body" style:height={`${$virtualizer.getTotalSize()}px`}>
      {#each $virtualizer.getVirtualItems() as v (v.key)}
        {@const row = rows[v.index]}
        {#if row}
          <div
            class="row"
            class:selected={row.id === selectedId}
            role="row"
            tabindex="-1"
            aria-rowindex={v.index + 1}
            aria-selected={row.id === selectedId}
            style:height={`${v.size}px`}
            style:transform={`translateY(${v.start}px)`}
            onclick={() => select(row)}
            onkeydown={(e) => e.key === "Enter" && select(row)}
          >
            <span class="name" role="gridcell" title={row.filename}>
              <Icon
                name={fileIcon({
                  url: row.original_url,
                  filename: row.filename,
                  category: row.category,
                })}
                size={16}
              />
              <span class="lines">
                <span class="ellipsis">{row.filename}</span>
                <span class="below ellipsis">{below(row)}</span>
              </span>
            </span>
            <span class="status" role="gridcell"><StatusCell {row} /></span>
            <span class="speed num" role="gridcell">{speed(row)}</span>
            <span class="left num" role="gridcell">{timeLeft(row)}</span>
            <span class="size num" role="gridcell">
              {row.total_bytes ? formatBytes(row.total_bytes) : ""}
            </span>
          </div>
        {/if}
      {/each}
    </div>
  </div>
</div>

<style>
  .table {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
    background: var(--bg-surface);
    container: table / inline-size;
  }
  .table:focus-visible {
    outline-offset: -2px;
  }
  .head,
  .row {
    display: grid;
    grid-template-columns: minmax(160px, 1fr) 176px 84px 84px 84px;
    align-items: center;
    column-gap: var(--sp-4);
    padding: 0 var(--sp-4);
  }
  .head {
    flex: none;
    height: var(--header-h);
    border-bottom: var(--hairline) solid var(--line-hairline);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .scroll {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden auto;
  }
  .body {
    position: relative;
    width: 100%;
  }
  .row {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    white-space: nowrap;
    contain: layout style;
    cursor: default;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.selected,
  .row.selected:hover {
    --track: var(--bg-surface);
    background: var(--bg-selected);
  }
  .row:focus-visible {
    outline-offset: -2px;
  }
  .row :is(.name, .status) {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }
  .row .name > :global(.icon) {
    flex: none;
    color: var(--text-muted);
  }
  .lines {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    color: var(--text-primary);
    font-size: var(--fs-md);
    font-weight: var(--fw-medium);
    line-height: 17px;
  }
  .below {
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-regular);
    line-height: 15px;
  }
  .selected .below {
    color: var(--text-secondary);
  }
  /* Beside the details there is no room for every column. The details have the rest. */
  @container table (max-width: 700px) {
    .head,
    .row {
      grid-template-columns: minmax(120px, 1fr) 160px 76px;
    }
    :is(.left, .size) {
      display: none;
    }
  }
  /* A phone: the name, and below it how far the download is. */
  @media (max-width: 719px) {
    .row {
      grid-template-columns: minmax(0, 1fr) auto;
      grid-template-areas:
        "name name"
        "status speed";
      align-content: center;
      row-gap: 5px;
      border-bottom: var(--hairline) solid var(--line-hairline);
    }
    .row .name {
      grid-area: name;
    }
    .row .status {
      grid-area: status;
      padding-left: 26px;
    }
    .row .speed {
      grid-area: speed;
      min-width: 72px;
    }
    .below {
      display: none;
    }
    /* The names of the columns stay for screen readers. */
    .head {
      position: absolute;
      width: 1px;
      height: 1px;
      padding: 0;
      border: 0;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }
</style>
