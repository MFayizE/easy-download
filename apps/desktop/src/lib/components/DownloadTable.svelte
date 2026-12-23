<script lang="ts">
  import { untrack } from "svelte";
  import { get } from "svelte/store";
  import { createVirtualizer } from "@tanstack/svelte-virtual";
  import {
    formatBytes,
    formatEta,
    formatPercent,
    formatProtocol,
    formatSpeed,
    formatStateLabel,
    formatTime,
    stateTone,
  } from "../format";
  import {
    isRowSelected,
    moveColumn,
    selectAllMatching,
    selectRange,
    selectSingle,
    toggleSelect,
    type SelectionState,
  } from "../windowCache";
  import {
    ALL_COLUMNS,
    type ColumnId,
    type ColumnPref,
    type DownloadRow,
    type SortPref,
  } from "../types";
  import Icon from "../brand/Icon.svelte";
  import type { IconName } from "../brand/icons";

  let {
    rowOrder,
    rowMap,
    totalCount,
    rowHeight = 36,
    bottomPaddingPx = 0,
    columns,
    sort,
    selection,
    focusedIndex,
    emptyMessage,
    onSelectionChange,
    onFocusIndexChange,
    onSortChange,
    onColumnsChange,
    onNeedMore,
    onVisibleRangeChange,
    onTogglePause,
    onDelete,
    onCancel,
    onCopyUrls,
    onInspect,
  }: {
    rowOrder: string[];
    rowMap: ReadonlyMap<string, DownloadRow>;
    totalCount: number;
    rowHeight?: number;
    bottomPaddingPx?: number;
    columns: ColumnPref[];
    sort: SortPref;
    selection: SelectionState;
    focusedIndex: number;
    emptyMessage: string;
    onSelectionChange: (next: SelectionState) => void;
    onFocusIndexChange: (index: number) => void;
    onSortChange: (next: SortPref) => void;
    onColumnsChange: (next: ColumnPref[]) => void;
    onNeedMore: (endIndex: number) => void;
    onVisibleRangeChange?: (start: number, end: number, viewportRows: number) => void;
    onTogglePause: (row: DownloadRow) => void;
    onDelete: (ids: string[], deleteFile: boolean) => void;
    onCancel: (row: DownloadRow) => void;
    onCopyUrls: (rows: DownloadRow[]) => void;
    onInspect: (row: DownloadRow) => void;
  } = $props();

  const HEADER_H = 32;
  let scrollEl = $state<HTMLDivElement | null>(null);
  let headerMenu = $state<{ x: number; y: number } | null>(null);
  let rowMenu = $state<{ x: number; y: number; row: DownloadRow } | null>(null);
  let resizing = $state<{ id: ColumnId; startX: number; startW: number } | null>(null);

  let visibleCols = $derived(columns.filter((c) => c.visible));
  let gridTemplate = $derived(
    visibleCols
      .map((c) => (c.id === "filename" ? `minmax(140px, ${c.width}px)` : `${c.width}px`))
      .join(" "),
  );
  let totalWidth = $derived(visibleCols.reduce((acc, c) => acc + c.width, 0));

  const virtualizer = createVirtualizer<HTMLDivElement, HTMLDivElement>({
    count: 0,
    getScrollElement: () => scrollEl,
    estimateSize: () => 36,
    overscan: 10,
    initialRect: { width: 1000, height: 600 },
    scrollPaddingStart: HEADER_H,
    scrollPaddingEnd: 0,
  });

  $effect(() => {
    const order = rowOrder;
    const h = rowHeight;
    const bp = bottomPaddingPx;
    const el = scrollEl;
    untrack(() => {
      const v = get(virtualizer);
      v.setOptions({
        count: order.length,
        getScrollElement: () => el,
        estimateSize: () => h,
        overscan: 10,
        initialRect: { width: 1000, height: 600 },
        scrollPaddingStart: HEADER_H,
        scrollPaddingEnd: bp,
        getItemKey: (index) => order[index] ?? String(index),
      });
      v.measure();
    });
  });

  let activeRowId = $derived(
    focusedIndex >= 0 && focusedIndex < rowOrder.length ? `dl-row-${rowOrder[focusedIndex]}` : undefined,
  );

  $effect(() => {
    const items = $virtualizer.getVirtualItems();
    const first = items[0];
    const last = items[items.length - 1];
    if (first && last && onVisibleRangeChange) {
      const viewportRows = Math.max(1, Math.ceil((scrollEl?.clientHeight ?? 600) / rowHeight));
      onVisibleRangeChange(first.index, last.index, viewportRows);
    }
    if (last && last.index >= rowOrder.length - 40 && rowOrder.length < totalCount) {
      onNeedMore(last.index);
    }
  });

  function colMeta(id: ColumnId) {
    return ALL_COLUMNS.find((c) => c.id === id);
  }

  function stateIcon(state: string): IconName {
    switch (state) {
      case "Completed":
        return "check";
      case "Paused":
        return "pause";
      case "Queued":
        return "clock";
      case "AwaitingRefresh":
        return "refresh";
      case "Failed":
        return "alert";
      case "Cancelled":
        return "ban";
      default:
        return "download";
    }
  }

  function handleHeaderClick(col: ColumnPref) {
    const meta = colMeta(col.id);
    if (!meta?.sortField) return;
    const dir = sort.field === meta.sortField && sort.dir === "desc" ? "asc" : "desc";
    onSortChange({ field: meta.sortField, dir });
  }

  function startResize(e: PointerEvent, col: ColumnPref) {
    e.stopPropagation();
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    resizing = { id: col.id, startX: e.clientX, startW: col.width };
  }

  function onResizeMove(e: PointerEvent) {
    if (!resizing) return;
    const meta = colMeta(resizing.id);
    const minW = meta?.minWidth ?? 48;
    const nextW = Math.max(minW, Math.round(resizing.startW + (e.clientX - resizing.startX)));
    onColumnsChange(
      columns.map((c) => (c.id === resizing?.id ? { ...c, width: nextW } : c)),
    );
  }

  function stopResize() {
    resizing = null;
  }

  function toggleColVisibility(id: ColumnId) {
    if (id === "filename" || id === "select") return;
    onColumnsChange(columns.map((c) => (c.id === id ? { ...c, visible: !c.visible } : c)));
  }

  function shiftColumn(id: ColumnId, delta: -1 | 1) {
    const idx = columns.findIndex((c) => c.id === id);
    const targetCol = columns[idx + delta];
    if (idx < 0 || !targetCol) return;
    onColumnsChange(moveColumn(columns, id, targetCol.id));
  }

  function handleRowClick(e: MouseEvent, row: DownloadRow, index: number) {
    onFocusIndexChange(index);
    if (e.shiftKey) {
      onSelectionChange(selectRange(selection, rowOrder, index, rowMap));
    } else if (e.ctrlKey || e.metaKey) {
      onSelectionChange(toggleSelect(selection, row.id, index));
    } else {
      onSelectionChange(selectSingle(row.id, index));
    }
    rowMenu = null;
    headerMenu = null;
  }

  function selectedIds(): string[] {
    if (selection.allMatching) {
      return rowOrder.filter((id) => !selection.excludedIds.has(id));
    }
    return Array.from(selection.ids);
  }

  function moveFocus(nextIdx: number, extend: boolean) {
    if (rowOrder.length === 0) return;
    const clamped = Math.max(0, Math.min(rowOrder.length - 1, nextIdx));
    onFocusIndexChange(clamped);
    const id = rowOrder[clamped];
    if (extend) {
      onSelectionChange(selectRange(selection, rowOrder, clamped, rowMap));
    } else if (id) {
      onSelectionChange(selectSingle(id, clamped));
    }
    $virtualizer.scrollToIndex(clamped, { align: "auto" });
  }

  function handleGridKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const pageRows = Math.max(1, Math.floor((scrollEl?.clientHeight ?? 400) / rowHeight) - 1);

    if (e.key === "ArrowDown") {
      e.preventDefault();
      moveFocus(focusedIndex + 1, e.shiftKey);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      moveFocus(focusedIndex - 1, e.shiftKey);
    } else if (e.key === "Home") {
      e.preventDefault();
      moveFocus(0, e.shiftKey);
    } else if (e.key === "End") {
      e.preventDefault();
      moveFocus(rowOrder.length - 1, e.shiftKey);
    } else if (e.key === "PageDown") {
      e.preventDefault();
      moveFocus(focusedIndex + pageRows, e.shiftKey);
    } else if (e.key === "PageUp") {
      e.preventDefault();
      moveFocus(focusedIndex - pageRows, e.shiftKey);
    } else if (mod && e.key.toLowerCase() === "a") {
      e.preventDefault();
      onSelectionChange(selectAllMatching());
    } else if (mod && e.key.toLowerCase() === "c") {
      const rows = selectedIds()
        .map((id) => rowMap.get(id))
        .filter((r): r is DownloadRow => Boolean(r));
      if (rows.length > 0) {
        e.preventDefault();
        onCopyUrls(rows);
      }
    } else if (e.key === " ") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        onTogglePause(row);
      }
    } else if (e.key === "Enter") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        onInspect(row);
      }
    } else if (e.key === "Delete") {
      const ids = selectedIds();
      if (ids.length > 0) {
        e.preventDefault();
        onDelete(ids, e.shiftKey);
      }
    } else if ((e.shiftKey && e.key === "F10") || e.key === "ContextMenu") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        rowMenu = { x: 120, y: 120, row };
      }
    } else if (e.key === "Escape") {
      rowMenu = null;
      headerMenu = null;
    }
  }

  function openHeaderMenu(e: MouseEvent) {
    e.preventDefault();
    rowMenu = null;
    headerMenu = { x: e.clientX, y: e.clientY };
  }

  function openRowMenu(e: MouseEvent, row: DownloadRow, index: number) {
    e.preventDefault();
    headerMenu = null;
    onFocusIndexChange(index);
    if (!isRowSelected(selection, row.id)) {
      onSelectionChange(selectSingle(row.id, index));
    }
    rowMenu = { x: e.clientX, y: e.clientY, row };
  }

  function closeMenus() {
    headerMenu = null;
    rowMenu = null;
  }
</script>

<svelte:window onclick={closeMenus} />

<div
  class="table-viewport"
  style={`scroll-padding-block-end:${bottomPaddingPx}px;`}
  bind:this={scrollEl}
  role="grid"
  aria-label="Downloads"
  aria-rowcount={Math.max(totalCount, rowOrder.length)}
  aria-colcount={visibleCols.length}
  aria-activedescendant={activeRowId}
  data-cache-size={rowMap.size}
  tabindex="0"
  data-focus-fallback
  onkeydown={handleGridKeydown}
  onpointermove={onResizeMove}
  onpointerup={stopResize}
>
  <div class="table-inner" style={`min-width:${totalWidth}px;`}>
    <div
      class="table-header"
      role="row"
      tabindex="-1"
      style={`grid-template-columns:${gridTemplate};`}
      oncontextmenu={openHeaderMenu}
    >
      {#each visibleCols as col (col.id)}
        {@const meta = colMeta(col.id)}
        {@const isSorted = meta?.sortField && sort.field === meta.sortField}
        <div
          class="th"
          class:num={meta?.numeric}
          role="columnheader"
          aria-sort={isSorted ? (sort.dir === "asc" ? "ascending" : "descending") : undefined}
        >
          {#if col.id === "select"}
            <input
              type="checkbox"
              aria-label="Select all matching downloads"
              checked={selection.allMatching && selection.excludedIds.size === 0}
              onchange={() =>
                onSelectionChange(
                  selection.allMatching
                    ? { ids: new Set(), anchorIndex: null, allMatching: false, excludedIds: new Set() }
                    : selectAllMatching(),
                )}
            />
          {:else if meta?.sortField}
            <button type="button" class="sort-btn" onclick={() => handleHeaderClick(col)}>
              <span>{meta.label}</span>
              {#if isSorted}
                <Icon name={sort.dir === "asc" ? "chevron-up" : "chevron-down"} size={16} />
              {/if}
            </button>
          {:else}
            <span>{meta?.label ?? col.id}</span>
          {/if}
          {#if col.id !== "select"}
            <span
              class="resize-handle"
              role="presentation"
              onpointerdown={(e) => startResize(e, col)}
            ></span>
          {/if}
        </div>
      {/each}
    </div>

    {#if rowOrder.length === 0}
      <div class="empty-state" role="row">
        <div role="gridcell">{emptyMessage}</div>
      </div>
    {:else}
      <div
        class="virtual-body"
        style={`height:${$virtualizer.getTotalSize()}px;`}
      >
        {#each $virtualizer.getVirtualItems() as vItem (vItem.key)}
          {@const id = rowOrder[vItem.index]}
          {@const row = id ? rowMap.get(id) : undefined}
          {#if row}
            {@const selected = isRowSelected(selection, row.id)}
            {@const pct = formatPercent(row.downloadedBytes, row.totalBytes)}
            {@const tone = stateTone(row.state)}
            <div
              id={`dl-row-${row.id}`}
              class="row"
              class:selected
              class:focused={vItem.index === focusedIndex}
              role="row"
              tabindex="-1"
              aria-rowindex={vItem.index + 1}
              aria-selected={selected}
              style={`height:${vItem.size}px;transform:translateY(${vItem.start}px);grid-template-columns:${gridTemplate};`}
              onclick={(e) => handleRowClick(e, row, vItem.index)}
              ondblclick={() => onInspect(row)}
              onkeydown={() => {}}
              oncontextmenu={(e) => openRowMenu(e, row, vItem.index)}
            >
              {#each visibleCols as col (col.id)}
                {#if col.id === "select"}
                  <div class="td select-cell" role="gridcell">
                    <input
                      type="checkbox"
                      aria-label={`Select ${row.filename}`}
                      checked={selected}
                      onclick={(e) => e.stopPropagation()}
                      onchange={() => onSelectionChange(toggleSelect(selection, row.id, vItem.index))}
                    />
                  </div>
                {:else if col.id === "filename"}
                  <div class="td name-cell" role="gridcell" title={row.filename}>
                    <span class="ellipsis">{row.filename}</span>
                  </div>
                {:else if col.id === "size"}
                  <div class="td num" role="gridcell" title={String(row.totalBytes ?? "Unknown")}>
                    {formatBytes(row.totalBytes)}
                  </div>
                {:else if col.id === "progress"}
                  <div class="td progress-cell" role="gridcell">
                    <div class="bar-track" aria-hidden="true">
                      <div
                        class="bar-fill"
                        class:done={row.state === "Completed"}
                        class:err={row.state === "Failed"}
                        style={`transform:scaleX(${pct / 100});`}
                      ></div>
                    </div>
                    <span class="num pct">{Math.round(pct)}%</span>
                  </div>
                {:else if col.id === "speed"}
                  <div class="td num" role="gridcell">{formatSpeed(row.speedBps)}</div>
                {:else if col.id === "eta"}
                  <div class="td num" role="gridcell">{formatEta(row.etaSecs)}</div>
                {:else if col.id === "protocol"}
                  <div class="td mono-center" role="gridcell">{formatProtocol(row.protocol)}</div>
                {:else if col.id === "status"}
                  <div class={`td status-cell tone-${tone}`} role="gridcell">
                    <Icon name={stateIcon(row.state)} size={16} />
                    <span class="ellipsis">{formatStateLabel(row.state, row.pauseReason)}</span>
                  </div>
                {:else if col.id === "added"}
                  <div class="td num" role="gridcell">{formatTime(row.createdAt)}</div>
                {:else if col.id === "category"}
                  <div class="td" role="gridcell"><span class="ellipsis">{row.category}</span></div>
                {:else if col.id === "destDir"}
                  <div class="td" role="gridcell" title={row.destDir}>
                    <span class="ellipsis">{row.destDir}</span>
                  </div>
                {/if}
              {/each}
            </div>
          {/if}
        {/each}
      </div>
    {/if}
  </div>
</div>

{#if headerMenu}
  <div
    class="menu"
    role="menu"
    tabindex="-1"
    style={`left:${headerMenu.x}px;top:${headerMenu.y}px;`}
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") closeMenus();
    }}
  >
    <div class="menu-title">Columns</div>
    {#each columns as col (col.id)}
      {@const meta = colMeta(col.id)}
      {#if col.id !== "select"}
        <div class="menu-row">
          <label class="menu-check">
            <input
              type="checkbox"
              checked={col.visible}
              disabled={col.id === "filename"}
              onchange={() => toggleColVisibility(col.id)}
            />
            <span>{meta?.label ?? col.id}</span>
          </label>
          <span class="menu-order">
            <button type="button" class="mini" aria-label={`Move ${meta?.label} left`} onclick={() => shiftColumn(col.id, -1)}><Icon name="chevron-left" size={16} /></button>
            <button type="button" class="mini" aria-label={`Move ${meta?.label} right`} onclick={() => shiftColumn(col.id, 1)}><Icon name="chevron-right" size={16} /></button>
          </span>
        </div>
      {/if}
    {/each}
  </div>
{/if}

{#if rowMenu}
  {@const r = rowMenu.row}
  <div
    class="menu"
    role="menu"
    tabindex="-1"
    style={`left:${rowMenu.x}px;top:${rowMenu.y}px;`}
    onclick={(e) => e.stopPropagation()}
    onkeydown={(e) => {
      if (e.key === "Escape") closeMenus();
    }}
  >
    <button
      type="button"
      class="menu-item"
      role="menuitem"
      onclick={() => {
        onTogglePause(r);
        closeMenus();
      }}
    >
      <Icon name={r.state === "Paused" || r.state === "Failed" ? "play" : "pause"} size={16} />
      <span>
        {r.state === "Paused" && r.pauseReason === "metered"
          ? "Resume anyway"
          : r.state === "Paused" || r.state === "Failed"
            ? "Resume"
            : "Pause"}
      </span>
    </button>
    <button
      type="button"
      class="menu-item"
      role="menuitem"
      onclick={() => {
        onCopyUrls([r]);
        closeMenus();
      }}
    >
      <Icon name="copy" size={16} />
      <span>Copy URL</span>
    </button>
    <button
      type="button"
      class="menu-item"
      role="menuitem"
      onclick={() => {
        onCancel(r);
        closeMenus();
      }}
    >
      <Icon name="ban" size={16} />
      <span>Cancel download</span>
    </button>
    <hr class="menu-sep" />
    <button
      type="button"
      class="menu-item danger"
      role="menuitem"
      onclick={() => {
        onDelete([r.id], false);
        closeMenus();
      }}
    >
      <Icon name="trash" size={16} />
      <span>Remove from list</span>
    </button>
    <button
      type="button"
      class="menu-item danger"
      role="menuitem"
      onclick={() => {
        onDelete([r.id], true);
        closeMenus();
      }}
    >
      <Icon name="trash" size={16} />
      <span>Delete file…</span>
    </button>
  </div>
{/if}

<style>
  .table-viewport {
    flex: 1;
    min-height: 0;
    overflow: auto;
    background: var(--bg-surface);
    position: relative;
    scroll-padding-block-start: var(--header-h);
  }
  .table-inner {
    position: relative;
  }
  .table-header {
    position: sticky;
    top: 0;
    z-index: 2;
    height: var(--header-h);
    display: grid;
    align-items: center;
    background: var(--bg-subtle);
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
    user-select: none;
  }
  .th {
    height: 100%;
    padding: 0 var(--sp-2);
    display: flex;
    align-items: center;
    position: relative;
    overflow: hidden;
    white-space: nowrap;
  }
  .th.num {
    justify-content: flex-end;
  }
  .sort-btn {
    background: transparent;
    border: 0;
    padding: 0;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    cursor: pointer;
    color: inherit;
    font: inherit;
    min-height: 24px;
  }
  .resize-handle {
    position: absolute;
    right: -3px;
    top: 0;
    width: 6px;
    height: 100%;
    cursor: col-resize;
  }
  .virtual-body {
    position: relative;
    width: 100%;
  }
  .row {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    display: grid;
    align-items: center;
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
    contain: layout style;
    cursor: default;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.selected,
  .row.selected:hover {
    background: var(--bg-selected);
  }
  .row.focused {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .td {
    padding: 0 var(--sp-2);
    overflow: hidden;
    white-space: nowrap;
    display: flex;
    align-items: center;
    min-width: 0;
  }
  .td.num {
    justify-content: flex-end;
  }
  .select-cell {
    justify-content: center;
    padding: 0;
  }
  .name-cell {
    font-weight: var(--fw-medium);
    color: var(--text-primary);
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .mono-center {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    justify-content: center;
    color: var(--text-secondary);
  }
  .progress-cell {
    gap: var(--sp-2);
  }
  .bar-track {
    flex: 1;
    height: 6px;
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    border-radius: 2px;
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    width: 100%;
    transform-origin: left center;
    background: var(--accent);
  }
  .bar-fill.done {
    background: var(--status-success);
  }
  .bar-fill.err {
    background: var(--status-danger);
  }
  .pct {
    width: 34px;
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .status-cell {
    gap: var(--sp-1);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .tone-success {
    color: var(--status-success);
  }
  .tone-warning {
    color: var(--status-warning);
  }
  .tone-danger {
    color: var(--status-danger);
  }
  .tone-info {
    color: var(--status-info);
  }
  .tone-muted {
    color: var(--text-secondary);
  }
  .empty-state {
    padding: var(--sp-5) var(--sp-4);
    text-align: center;
    color: var(--text-muted);
    font-size: var(--fs-md);
  }
  .menu {
    position: fixed;
    z-index: 50;
    min-width: 180px;
    padding: var(--sp-1);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    display: flex;
    flex-direction: column;
  }
  .menu-title {
    padding: var(--sp-1) var(--sp-2);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
  }
  .menu-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px var(--sp-2);
    font-size: var(--fs-sm);
    gap: var(--sp-2);
  }
  .menu-check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    cursor: pointer;
  }
  .menu-order {
    display: flex;
    gap: 2px;
  }
  .mini {
    width: 24px;
    height: 24px;
    padding: 0;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    cursor: pointer;
  }
  .menu-item {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 6px var(--sp-2);
    border: 0;
    background: transparent;
    border-radius: var(--radius-sm);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
    min-height: 24px;
  }
  .menu-item:hover {
    background: var(--bg-hover);
  }
  .menu-item.danger {
    color: var(--status-danger);
  }
  .menu-sep {
    border: 0;
    border-top: var(--hairline) solid var(--line-hairline);
    margin: var(--sp-1) 0;
  }
</style>
