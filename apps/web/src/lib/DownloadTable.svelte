<script lang="ts">
  import { createVirtualizer } from "@tanstack/svelte-virtual";
  import { get } from "svelte/store";
  import { untrack } from "svelte";
  import { formatBytes, formatEta, formatPercent, formatSpeed } from "./format";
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

  const ROW_H = 36;
  let scrollEl = $state<HTMLDivElement | null>(null);

  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0,
    getScrollElement: () => scrollEl,
    estimateSize: () => ROW_H,
    overscan: 10,
    initialRect: { width: 1000, height: 600 },
  });

  $effect(() => {
    const list = rows;
    const el = scrollEl;
    untrack(() => {
      const v = get(virtualizer);
      v.setOptions({
        count: list.length,
        getScrollElement: () => el,
        estimateSize: () => ROW_H,
        overscan: 10,
        initialRect: { width: 1000, height: 600 },
        getItemKey: (i) => list[i]?.id ?? i,
      });
      v.measure();
    });
  });

  function tone(state: string): string {
    if (state === "Completed") return "success";
    if (state === "Failed" || state === "Cancelled") return "danger";
    if (state === "Paused" || state === "AwaitingRefresh") return "warning";
    if (state === "Queued") return "muted";
    return "info";
  }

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

<div class="table" role="grid" aria-label="Downloads" aria-rowcount={rows.length} tabindex="0" onkeydown={move}>
  <div class="head" role="row">
    <span role="columnheader">Name</span>
    <span role="columnheader" class="r">Size</span>
    <span role="columnheader">Progress</span>
    <span role="columnheader" class="r">Speed</span>
    <span role="columnheader" class="r">ETA</span>
    <span role="columnheader">State</span>
  </div>
  <div class="scroll" bind:this={scrollEl} role="rowgroup">
    {#if rows.length === 0}
      <div class="empty muted">{emptyMessage}</div>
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
              <span class="name" role="gridcell" title={row.filename}>{row.filename}</span>
              <span class="num" role="gridcell">{formatBytes(row.total_bytes ?? null)}</span>
              <span role="gridcell" class="progress">
                <span class="bar" role="progressbar" aria-valuenow={Math.round(pct)} aria-valuemin="0" aria-valuemax="100" aria-label={`${row.filename} progress`}>
                  <span class="fill" style={`width:${pct}%`}></span>
                </span>
                <span class="num pct">{pct.toFixed(0)}%</span>
              </span>
              <span class="num" role="gridcell">{formatSpeed(row.speed_bps)}</span>
              <span class="num" role="gridcell">{formatEta(row.eta_secs)}</span>
              <span role="gridcell" class={`state ${tone(row.state)}`}>{row.state}</span>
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
  .head,
  .row {
    display: grid;
    grid-template-columns: minmax(160px, 1fr) 90px minmax(120px, 200px) 90px 80px 110px;
    align-items: center;
    column-gap: var(--sp-3);
    padding: 0 var(--sp-3);
  }
  .head {
    height: var(--header-h);
    border-bottom: var(--hairline) solid var(--line-strong);
    color: var(--text-secondary);
    font-weight: var(--fw-medium);
    background: var(--bg-subtle);
  }
  .r {
    text-align: right;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    overflow: auto;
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
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .progress {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .bar {
    flex: 1;
    height: 6px;
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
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
    padding: var(--sp-5);
    text-align: center;
  }
  @media (max-width: 720px) {
    .head,
    .row {
      grid-template-columns: minmax(120px, 1fr) 100px 90px;
    }
    .head span:nth-child(2),
    .head span:nth-child(4),
    .head span:nth-child(5),
    .row > span:nth-child(2),
    .row > span:nth-child(4),
    .row > span:nth-child(5) {
      display: none;
    }
  }
</style>
