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
    shortReason,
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
  import { fileIcon } from "../fileKind";
  import type { RowActions } from "../rowActions";
  import { canOpen, canPause, canResume, isMissing } from "../rowState";
  import RowMenu from "./RowMenu.svelte";

  let {
    rowOrder,
    rowMap,
    totalCount,
    rowHeight = 42,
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
    actions,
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
    actions: RowActions;
  } = $props();

  const HEADER_H = 32;
  let scrollEl = $state<HTMLDivElement | null>(null);
  let headerMenu = $state<{ x: number; y: number } | null>(null);
  let rowMenu = $state<{ x: number; y: number } | null>(null);
  let resizing = $state<{ id: ColumnId; startX: number; startW: number } | null>(null);

  /** Columns that go first when the window is too narrow for all. The state always stays. */
  const LESS_IMPORTANT: readonly ColumnId[] = [
    "destDir",
    "category",
    "added",
    "protocol",
    "eta",
    "speed",
    "size",
  ];
  const MIN_NAME_PX = 120;
  /** Other columns go before a name gets shorter than this. */
  const GOOD_NAME_PX = 200;
  let viewportPx = $state(0);

  const widthOf = (cols: readonly ColumnPref[], namePx = MIN_NAME_PX) =>
    cols.reduce((sum, c) => sum + (c.id === "filename" ? namePx : c.width), 0);

  let visibleCols = $derived.by(() => {
    let cols = columns.filter((c) => c.visible);
    for (const id of LESS_IMPORTANT) {
      if (viewportPx === 0 || widthOf(cols, GOOD_NAME_PX) <= viewportPx) break;
      cols = cols.filter((c) => c.id !== id);
    }
    return cols;
  });
  let gridTemplate = $derived(
    visibleCols
      .map((c) => (c.id === "filename" ? `minmax(${MIN_NAME_PX}px, ${c.width}px)` : `${c.width}px`))
      .join(" "),
  );
  let totalWidth = $derived(widthOf(visibleCols));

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

  /** A complete file opens. For everything else there are the details. */
  function openOrInspect(row: DownloadRow) {
    if (canOpen(row)) actions.open(row.id);
    else actions.inspect(row);
  }

  /** What stands under the name of a download that did not work. */
  function reasonOf(row: DownloadRow): string {
    if (isMissing(row)) return "The file was moved or deleted.";
    return ["Failed", "AwaitingRefresh", "Queued"].includes(row.state)
      ? shortReason(row.errorMessage)
      : "";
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

  const selectedRows = () => selectedIds().flatMap((id) => rowMap.get(id) ?? []);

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
      const rows = selectedRows();
      if (rows.length > 0) {
        e.preventDefault();
        actions.copyUrls(rows);
      }
    } else if (e.key === " ") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        actions.togglePause(row);
      }
    } else if (e.key === "Enter") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        openOrInspect(row);
      }
    } else if (e.key === "Delete") {
      const ids = selectedIds();
      if (ids.length > 0) {
        e.preventDefault();
        actions.remove(ids, e.shiftKey);
      }
    } else if ((e.shiftKey && e.key === "F10") || e.key === "ContextMenu") {
      const id = rowOrder[focusedIndex];
      const row = id ? rowMap.get(id) : undefined;
      if (row) {
        e.preventDefault();
        if (!isRowSelected(selection, row.id)) onSelectionChange(selectSingle(row.id, focusedIndex));
        const box = document.getElementById(`dl-row-${row.id}`)?.getBoundingClientRect();
        rowMenu = { x: (box?.left ?? 0) + 48, y: box?.bottom ?? 120 };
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
    rowMenu = { x: e.clientX, y: e.clientY };
  }

  function closeMenus() {
    headerMenu = null;
    rowMenu = null;
  }
</script>

<svelte:window onclick={closeMenus} />

{#snippet quick(label: string, icon: IconName, run: () => void)}
  <!-- For the mouse. The keyboard has Space, Enter and the menu of the row. -->
  <button
    type="button"
    class="btn icon-only small"
    tabindex="-1"
    aria-label={label}
    title={label}
    onclick={(e) => {
      e.stopPropagation();
      run();
    }}
    ondblclick={(e) => e.stopPropagation()}
  >
    <Icon name={icon} size={16} />
  </button>
{/snippet}

<div
  class="table-viewport"
  style={`scroll-padding-block-end:${bottomPaddingPx}px;`}
  bind:this={scrollEl}
  bind:clientWidth={viewportPx}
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
            {@const missing = isMissing(row)}
            {@const tone = missing ? "warning" : stateTone(row.state)}
            {@const reason = reasonOf(row)}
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
              ondblclick={() => openOrInspect(row)}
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
                    <Icon name={fileIcon(row)} size={16} />
                    <span class="name">
                      <span class="ellipsis">{row.filename}</span>
                      {#if reason}
                        <span class="ellipsis reason" title={row.errorMessage ?? reason}>{reason}</span>
                      {/if}
                    </span>
                    <span class="quick">
                      {#if canPause(row) || canResume(row)}
                        {@render quick(
                          canPause(row) ? "Pause" : "Resume",
                          canPause(row) ? "pause" : "play",
                          () => actions.togglePause(row),
                        )}
                      {/if}
                      {#if canOpen(row)}
                        {@render quick("Open", "external", () => actions.open(row.id))}
                        {@render quick("Show in folder", "folder", () => actions.reveal(row.id))}
                        {@render quick("Copy link", "copy", () => actions.copyUrls([row]))}
                      {/if}
                    </span>
                  </div>
                {:else if col.id === "size"}
                  <div class="td num" role="gridcell" title={String(row.totalBytes ?? "Unknown")}>
                    {formatBytes(row.totalBytes)}
                  </div>
                {:else if col.id === "progress"}
                  <div class="td progress-cell" role="gridcell">
                    <div class="bar-track" aria-hidden="true">
                      <div
                        class={`bar-fill tone-${tone}`}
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
                  <div class="td status-cell" role="gridcell">
                    <span class={`status-pill tone-${tone}`}>
                      <Icon name={missing ? "alert" : stateIcon(row.state)} size={14} />
                      <span class="ellipsis">
                        {missing
                          ? "File missing"
                          : formatStateLabel(row.state, row.pauseReason, row.errorCode)}
                      </span>
                    </span>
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
            <span>
              {meta?.label ?? col.id}{col.visible && !visibleCols.some((c) => c.id === col.id)
                ? " (no room now)"
                : ""}
            </span>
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
  <RowMenu
    x={rowMenu.x}
    y={rowMenu.y}
    rows={selectedRows()}
    ids={selectedIds()}
    {actions}
    onClose={closeMenus}
  />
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
    background: var(--bg-app);
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: 11px;
    font-weight: var(--fw-bold);
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-muted);
    user-select: none;
  }
  .th {
    height: 100%;
    padding: 0 10px;
    display: flex;
    align-items: center;
    position: relative;
    overflow: hidden;
    white-space: nowrap;
  }
  .th.num {
    justify-content: flex-end;
    font-family: inherit;
  }
  .sort-btn {
    background: transparent;
    border: 0;
    padding: 0;
    display: inline-flex;
    align-items: center;
    gap: 4px;
    cursor: pointer;
    color: inherit;
    font: inherit;
    letter-spacing: inherit;
    text-transform: inherit;
    min-height: 26px;
  }
  .sort-btn:hover {
    color: var(--text-primary);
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
    user-select: none;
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
    transition: background-color var(--t-fast) ease;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.selected,
  .row.selected:hover {
    background: var(--bg-selected);
  }
  .row.focused {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  .td {
    padding: 0 10px;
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
    gap: 10px;
  }
  .name-cell > :global(.icon) {
    color: var(--text-muted);
    flex-shrink: 0;
  }
  .name {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    line-height: 17px;
  }
  .reason {
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-regular);
    line-height: 14px;
  }
  .quick {
    display: none;
    gap: 4px;
  }
  .row:hover .quick {
    display: flex;
  }
  .mono-center {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    justify-content: center;
    color: var(--text-muted);
  }
  .progress-cell {
    gap: var(--sp-2);
  }
  .bar-track {
    flex: 1;
    height: 6px;
    background: var(--bg-subtle);
    border-radius: var(--radius-pill);
    overflow: hidden;
  }
  .bar-fill {
    height: 100%;
    width: 100%;
    transform-origin: left center;
    border-radius: var(--radius-pill);
    background: var(--accent);
  }
  .bar-fill.tone-success {
    background: var(--status-success);
  }
  .bar-fill.tone-warning {
    background: var(--status-warning);
  }
  .bar-fill.tone-danger {
    background: var(--status-danger);
  }
  .pct {
    width: 34px;
    font-size: var(--fs-xs);
    color: var(--text-muted);
  }
  .status-cell {
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
  }
  .status-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    max-width: 100%;
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    background: var(--bg-subtle);
    color: var(--text-secondary);
  }
  .status-pill.tone-success {
    background: var(--status-success-bg);
    color: var(--status-success);
  }
  .status-pill.tone-warning {
    background: var(--status-warning-bg);
    color: var(--status-warning);
  }
  .status-pill.tone-danger {
    background: var(--status-danger-bg);
    color: var(--status-danger);
  }
  .status-pill.tone-info {
    background: var(--status-info-bg);
    color: var(--status-info);
  }
  .status-pill.tone-muted {
    background: var(--bg-subtle);
    color: var(--text-muted);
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
    min-width: 200px;
    padding: 6px;
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    display: flex;
    flex-direction: column;
    gap: 2px;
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
</style>
