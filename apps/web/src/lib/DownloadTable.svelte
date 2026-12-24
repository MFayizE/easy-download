<script lang="ts">
  import { createVirtualizer } from "@tanstack/svelte-virtual";
  import { get } from "svelte/store";
  import { untrack } from "svelte";
  import Icon from "./brand/Icon.svelte";
  import type { IconName } from "./brand/icons";
  import { fileIcon } from "./fileKind";
  import { formatBytes, formatEta, formatPercent, formatSpeed, formatStateLabel, stateTone } from "./format";
  import { narrow } from "./media";
  import type { Row } from "./types";

  let {
    rows,
    selectedId,
    onSelect,
    emptyMessage,
  }: {
    rows: readonly Row[];
    selectedId: string | null;
    onSelect: (row: Row) => void;
    emptyMessage: string;
  } = $props();

  // One line, or two on a phone.
  let rowHeight = $derived(narrow.current ? 60 : 36);
  let scrollEl = $state<HTMLDivElement | null>(null);

  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0,
    getScrollElement: () => scrollEl,
    estimateSize: () => 36,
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

  const STATE_ICONS: Record<string, IconName> = {
    Queued: "clock",
    Paused: "pause",
    AwaitingRefresh: "refresh",
    Completed: "check",
    Failed: "alert",
    Cancelled: "ban",
  };

  function move(e: KeyboardEvent) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const i = rows.findIndex((r) => r.id === selectedId);
    const next = Math.max(0, Math.min(rows.length - 1, i + (e.key === "ArrowDown" ? 1 : -1)));
    const row = rows[next];
    if (row) {
      onSelect(row);
      get(virtualizer).scrollToIndex(next, { align: "auto" });
    }
  }
</script>

<div class="table" role="grid" aria-label="Downloads" aria-rowcount={rows.length} tabindex="0" data-focus-fallback onkeydown={move}>
  <div class="head" role="row">
    <span role="columnheader" class="name">Name</span>
    <span role="columnheader" class="size r">Size</span>
    <span role="columnheader" class="progress">Progress</span>
    <span role="columnheader" class="speed r">Speed</span>
    <span role="columnheader" class="eta r">Time left</span>
    <span role="columnheader" class="state">State</span>
  </div>
  <div class="scroll" bind:this={scrollEl} role="rowgroup">
    {#if rows.length === 0}
      <div class="empty"><Icon name="download" /><p>{emptyMessage}</p></div>
    {:else}
      <div class="body" style={`height:${$virtualizer.getTotalSize()}px;`}>
        {#each $virtualizer.getVirtualItems() as v (v.key)}
          {@const row = rows[v.index]}
          {#if row}
            {@const pct = formatPercent(row.downloaded_bytes, row.total_bytes ?? null)}
            <div
              class="row"
              class:selected={row.id === selectedId}
              role="row"
              tabindex="-1"
              aria-rowindex={v.index + 1}
              aria-selected={row.id === selectedId}
              style={`height:${v.size}px;transform:translateY(${v.start}px);`}
              onclick={() => onSelect(row)}
              onkeydown={(e) => e.key === "Enter" && onSelect(row)}
            >
              <span class="name" role="gridcell" title={row.filename}>
                <Icon name={fileIcon({ url: row.original_url, filename: row.filename, category: row.category })} size={16} />
                <span class="ellipsis">{row.filename}</span>
              </span>
              <span class="size num" role="gridcell">{formatBytes(row.total_bytes ?? null)}</span>
              <span class="progress" role="gridcell">
                <span class="bar" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin="0" aria-valuemax="100" aria-label={`${row.filename} progress`}>
                  <span class="fill" style={`width:${pct}%`}></span>
                </span>
                <span class="num pct">{pct.toFixed(0)}%</span>
              </span>
              <span class="speed num" role="gridcell">{formatSpeed(row.speed_bps)}</span>
              <span class="eta num" role="gridcell">{formatEta(row.eta_secs)}</span>
              <span class={`state ${stateTone(row.state)}`} role="gridcell">
                <Icon name={STATE_ICONS[row.state] ?? "download"} size={16} />
                <span class="ellipsis">{formatStateLabel(row.state, row.pause_reason)}</span>
              </span>
            </div>
          {/if}
        {/each}
      </div>
    {/if}
  </div>
</div>

<style>
  .table {
    display: flex;
    flex-direction: column;
    min-height: 0;
    flex: 1;
    background: var(--bg-surface);
  }
  .table:focus-visible {
    outline-offset: -2px;
  }
  .head,
  .row {
    display: grid;
    grid-template-columns: minmax(160px, 1fr) 90px minmax(120px, 200px) 90px 80px 124px;
    align-items: center;
    column-gap: var(--sp-3);
    padding: 0 var(--sp-3);
  }
  .head {
    height: var(--header-h);
    flex-shrink: 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    background: var(--bg-subtle);
  }
  .r {
    text-align: right;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: hidden auto;
    position: relative;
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
    border-bottom: var(--hairline) solid var(--line-hairline);
    cursor: default;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.selected {
    background: var(--bg-selected);
  }
  .row .name,
  .row .state {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
  }
  .row .name > :global(.icon) {
    color: var(--text-secondary);
  }
  .row .state {
    gap: var(--sp-1);
    font-size: var(--fs-sm);
  }
  .row .num {
    font-size: var(--fs-sm);
  }
  .progress {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
  }
  .bar {
    flex: 1;
    height: 6px;
    background: var(--line-hairline);
    border-radius: 3px;
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .pct {
    width: 34px;
  }
  .state.success {
    color: var(--status-success);
  }
  .state.danger {
    color: var(--status-danger);
  }
  .state.warning {
    color: var(--status-warning);
  }
  .state.info {
    color: var(--status-info);
  }
  .state.muted {
    color: var(--text-muted);
  }
  .empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--sp-2);
    padding: 48px var(--sp-5);
    text-align: center;
    color: var(--text-secondary);
  }
  .empty p {
    margin: 0;
  }
  @media (forced-colors: active) {
    .bar {
      border: 1px solid CanvasText;
    }
    .fill {
      background: Highlight;
      forced-color-adjust: none;
    }
  }
  .row.selected .bar {
    background: var(--bg-surface);
  }
  /* Beside the filters there is no room for every column. The details have the rest. */
  @media (max-width: 979px) {
    .head,
    .row {
      grid-template-columns: minmax(120px, 1fr) minmax(90px, 160px) 84px 116px;
    }
    .size,
    .eta {
      display: none;
    }
  }
  /* Two lines: name and state, then progress and speed. */
  @media (max-width: 719px) {
    .row {
      grid-template-columns: minmax(0, 1fr) auto;
      grid-template-areas:
        "name state"
        "progress speed";
      align-content: center;
      row-gap: var(--sp-1);
    }
    .row .name {
      grid-area: name;
    }
    .row .state {
      grid-area: state;
      justify-content: flex-end;
    }
    .row .progress {
      grid-area: progress;
    }
    .row .speed {
      grid-area: speed;
      min-width: 72px;
    }
    /* The names of the columns stay for screen readers. */
    .head {
      position: absolute;
      width: 1px;
      height: 1px;
      padding: 0;
      overflow: hidden;
      clip-path: inset(50%);
      border: 0;
    }
  }
</style>
