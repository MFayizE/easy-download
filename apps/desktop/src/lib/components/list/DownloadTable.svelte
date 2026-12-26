<script lang="ts">
  import {
    formatBytes,
    formatEta,
    formatProtocol,
    formatSpeed,
    formatWhen,
    shortReason,
  } from "../../format";
  import {
    isRowSelected,
    selectAllMatching,
    selectRange,
    selectSingle,
    toggleSelect,
    type SelectionState,
  } from "../../windowCache";
  import {
    ALL_COLUMNS,
    type ColumnId,
    type ColumnPref,
    type DownloadRow,
    type LinePlace,
    type SortPref,
  } from "../../types";
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import { fileIcon, isTorrent } from "../../fileKind";
  import { lineNote, queueNote } from "../../queues";
  import { torrentWork } from "../../torrents";
  import { commandsFor, type RowActions, type Work } from "../../rowActions";
  import { canExtract, canOpen, canPause, canResume, isMissing } from "../../rowState";
  import { rowWindow, scrollTopFor } from "../../rowWindow";
  import ColumnMenu from "./ColumnMenu.svelte";
  import Menu from "../Menu.svelte";
  import StatusCell from "./StatusCell.svelte";

  let {
    rowOrder,
    rowMap,
    totalCount,
    rowHeight,
    bottomPaddingPx = 0,
    columns,
    sort,
    canArrange = false,
    selection,
    focusedIndex,
    emptyMessage,
    work,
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
    /** `--row-h` in pixels. */
    rowHeight: number;
    bottomPaddingPx?: number;
    columns: ColumnPref[];
    sort: SortPref;
    /** The rows are the waiting line, and the user can move them. */
    canArrange?: boolean;
    selection: SelectionState;
    focusedIndex: number;
    emptyMessage: string;
    work: Work;
    onSelectionChange: (next: SelectionState) => void;
    onFocusIndexChange: (index: number) => void;
    onSortChange: (next: SortPref) => void;
    onColumnsChange: (next: ColumnPref[]) => void;
    onNeedMore: (endIndex: number) => void;
    onVisibleRangeChange?: (start: number, end: number, viewportRows: number) => void;
    actions: RowActions;
  } = $props();

  /** `--header-h` in pixels. */
  const HEADER_H = 30;
  /** From this height on, a row has room for a second line. */
  const TWO_LINES_PX = 40;
  let scrollEl = $state<HTMLDivElement | null>(null);
  let headerMenu = $state<{ x: number; y: number } | null>(null);
  /** The press on the button has closed the menu before the click arrives. */
  let columnsWereOpen = false;
  let rowMenu = $state<{ x: number; y: number } | null>(null);
  let resizing = $state<{ id: ColumnId; startX: number; startW: number } | null>(null);

  /** Columns that go first when the window is too narrow for all. The state always stays. */
  const LESS_IMPORTANT: readonly ColumnId[] = [
    "destDir",
    "category",
    "protocol",
    "added",
    "eta",
    "size",
    "speed",
  ];
  const MIN_NAME_PX = 120;
  /** Other columns go before a name gets shorter than this. */
  const GOOD_NAME_PX = 260;
  let viewportPx = $state(0);

  /** Room at the end of the header for the button that chooses the columns. */
  const END_PX = 36;

  const widthOf = (cols: readonly ColumnPref[], namePx = MIN_NAME_PX) =>
    cols.reduce((sum, c) => sum + (c.id === "filename" ? namePx : c.width), END_PX);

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
      .map((c) => (c.id === "filename" ? `minmax(${MIN_NAME_PX}px, 1fr)` : `${c.width}px`))
      .concat(`${END_PX}px`)
      .join(" "),
  );
  let totalWidth = $derived(widthOf(visibleCols));

  let scrollTop = $state(0);
  let viewportHeightPx = $state(0);
  let view = $derived({
    scrollTop,
    // Not measured yet at the first drawing.
    viewportPx: viewportHeightPx || 600,
    headerPx: HEADER_H,
    rowPx: rowHeight,
  });
  let live = $derived(rowWindow(view, rowOrder.length));
  // Numbers, so that nothing is drawn again while the same rows stay in view.
  let start = $derived(live.start);
  let end = $derived(live.end);
  let liveRows = $derived(
    rowOrder.slice(start, end).flatMap((id, i) => {
      const row = rowMap.get(id);
      return row ? [{ row, index: start + i }] : [];
    }),
  );

  let activeRowId = $derived(
    focusedIndex >= 0 && focusedIndex < rowOrder.length ? `dl-row-${rowOrder[focusedIndex]}` : undefined,
  );

  $effect(() => {
    if (end === 0) return;
    onVisibleRangeChange?.(start, end - 1, Math.ceil(view.viewportPx / rowHeight));
    if (end > rowOrder.length - 40 && rowOrder.length < totalCount) onNeedMore(end - 1);
  });

  function colMeta(id: ColumnId) {
    return ALL_COLUMNS.find((c) => c.id === id);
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

  /** A complete file opens. For everything else there are the details. */
  function openOrInspect(row: DownloadRow) {
    if (canOpen(row)) actions.open(row.id);
    else actions.inspect(row);
  }

  /** Why a download did not work. */
  function reasonOf(row: DownloadRow): string {
    if (isMissing(row)) return "The file was moved or deleted.";
    if (row.state === "Completed" && row.extract) return "Needs its password to be extracted.";
    return ["Failed", "AwaitingRefresh", "Queued"].includes(row.state)
      ? shortReason(row.errorMessage)
      : "";
  }

  /** The website that a download comes from. */
  function siteOf(row: DownloadRow): string {
    if (isTorrent(row)) return "Torrent";
    return URL.canParse(row.url) ? new URL(row.url).hostname.replace(/^www\./, "") : "";
  }

  /** Where it comes from, its queue, and what follows. */
  const sourceOf = (row: DownloadRow): string =>
    [
      siteOf(row),
      torrentWork(row),
      ...lineNote(row),
      queueNote(row, work.queues),
      work.willExtract(row) ? "Extracted when done" : "",
    ]
      .filter(Boolean)
      .join(" · ");

  /** A row leaves the document when it is scrolled away, and would take the keyboard focus with it. */
  const focusGrid = () => scrollEl?.focus({ preventScroll: true });

  function handleRowClick(e: MouseEvent, row: DownloadRow, index: number) {
    focusGrid();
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

  /** The row that is being dragged, and the line where it would go: above the row with this index. */
  let dragged = $state<number | null>(null);
  let gap = $state<number | null>(null);

  /** Moves a row of the waiting line, together with the others that are selected. */
  function arrange(from: number, to: number) {
    const id = rowOrder[from];
    if (!canArrange || !id || to < 0) return;
    const ids = isRowSelected(selection, id) ? selectedIds() : [id];
    const next = rowOrder.slice(to).find((other) => !ids.includes(other));
    const place: LinePlace = next ? { before: next } : "last";
    actions.arrange(rowOrder.filter((other) => ids.includes(other)), place);
  }

  function dragOver(e: DragEvent, index: number) {
    if (dragged === null) return;
    e.preventDefault();
    e.stopPropagation();
    gap = index > dragged ? index + 1 : index;
  }

  function drop(e: DragEvent) {
    if (dragged === null || gap === null) return;
    e.preventDefault();
    e.stopPropagation();
    arrange(dragged, gap);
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
    focusGrid();
    if (scrollEl) {
      scrollEl.scrollTop = scrollTopFor(clamped, view, bottomPaddingPx);
      scrollTop = scrollEl.scrollTop;
    }
  }

  function handleGridKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const pageRows = Math.max(1, Math.floor(view.viewportPx / rowHeight) - 1);

    if (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
      e.preventDefault();
      arrange(focusedIndex, focusedIndex + (e.key === "ArrowUp" ? -1 : 2));
    } else if (e.key === "ArrowDown") {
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

  /** The menu behind the button at the end of the header, for those without a right mouse button. */
  function openColumns(e: MouseEvent & { currentTarget: HTMLElement }) {
    const { left, bottom } = e.currentTarget.getBoundingClientRect();
    rowMenu = null;
    headerMenu = columnsWereOpen ? null : { x: left, y: bottom };
    columnsWereOpen = false;
  }
</script>

{#snippet quick(label: string, icon: IconName, run: () => void)}
  <!-- For the mouse. The keyboard has Space, Enter and the menu of the row. -->
  <button
    type="button"
    class="btn ghost icon-only small"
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
  bind:clientHeight={viewportHeightPx}
  onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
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
          {#if col.id !== "select" && col.id !== "filename"}
            <span
              class="resize-handle"
              role="presentation"
              onpointerdown={(e) => startResize(e, col)}
            ></span>
          {/if}
        </div>
      {/each}
      <div class="th end" role="columnheader">
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Choose columns"
          title="Choose columns"
          onpointerdown={() => (columnsWereOpen = headerMenu !== null)}
          onclick={openColumns}
        >
          <Icon name="sliders" size={16} />
        </button>
      </div>
    </div>

    {#if rowOrder.length === 0}
      <div class="empty-state" role="row">
        <div role="gridcell">{emptyMessage}</div>
      </div>
    {:else}
      <div
        class="virtual-body"
        style={`height:${rowOrder.length * rowHeight}px;`}
      >
        {#each liveRows as { row, index } (row.id)}
          {@const selected = isRowSelected(selection, row.id)}
          {@const reason = reasonOf(row)}
          {@const source = reason || rowHeight < TWO_LINES_PX ? "" : sourceOf(row)}
          <div
            id={`dl-row-${row.id}`}
            class="row"
            class:selected
            class:focused={index === focusedIndex}
            class:above={gap === index}
            class:under={gap === index + 1 && gap === rowOrder.length}
            draggable={canArrange}
            ondragstart={(e) => {
              dragged = index;
              // A type of its own: the window takes links.
              e.dataTransfer?.setData("application/x-downdeck-row", row.id);
            }}
            ondragover={(e) => dragOver(e, index)}
            ondrop={drop}
            ondragend={() => (dragged = gap = null)}
            role="row"
            tabindex="-1"
            aria-rowindex={index + 1}
            aria-selected={selected}
            style={`height:${rowHeight}px;transform:translateY(${index * rowHeight}px);grid-template-columns:${gridTemplate};`}
            onclick={(e) => handleRowClick(e, row, index)}
            ondblclick={() => openOrInspect(row)}
            onkeydown={() => {}}
            oncontextmenu={(e) => openRowMenu(e, row, index)}
          >
            {#each visibleCols as col (col.id)}
              {#if col.id === "select"}
                <div class="td select-cell" role="gridcell">
                  <input
                    type="checkbox"
                    aria-label={`Select ${row.filename}`}
                    checked={selected}
                    onclick={(e) => {
                      e.stopPropagation();
                      // Only for the mouse. The keyboard stays on the checkbox.
                      if (e.detail > 0) focusGrid();
                    }}
                    onchange={() => onSelectionChange(toggleSelect(selection, row.id, index))}
                  />
                </div>
              {:else if col.id === "filename"}
                <div class="td name-cell" role="gridcell" title={row.filename}>
                  <Icon name={fileIcon(row)} size={16} />
                  <span class="name">
                    <span class="ellipsis">{row.filename}</span>
                    {#if reason}
                      <span class="ellipsis below" title={row.errorMessage ?? reason}>{reason}</span>
                    {:else if source}
                      <span class="ellipsis below">{source}</span>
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
                      {#if canExtract(row)}
                        {@render quick("Extract", "extract", () => actions.extract([row]))}
                      {:else}
                        {@render quick("Copy link", "copy", () => actions.copyUrls([row]))}
                      {/if}
                    {/if}
                  </span>
                </div>
              {:else if col.id === "size"}
                <div class="td num" role="gridcell" title={String(row.totalBytes ?? "Unknown")}>
                  {row.totalBytes === null ? "" : formatBytes(row.totalBytes)}
                </div>
              {:else if col.id === "speed"}
                <div class="td num" role="gridcell">{row.state === "Running" && row.speedBps ? formatSpeed(row.speedBps) : ""}</div>
              {:else if col.id === "eta"}
                <div class="td num" role="gridcell">{row.state !== "Running" || row.etaSecs == null ? "" : formatEta(row.etaSecs)}</div>
              {:else if col.id === "protocol"}
                <div class="td" role="gridcell">{row.protocol ? formatProtocol(row.protocol) : ""}</div>
              {:else if col.id === "status"}
                <div class="td status-cell" role="gridcell"><StatusCell {row} doing={work.doing.get(row.id)} /></div>
              {:else if col.id === "added"}
                <div class="td num" role="gridcell" title={new Date(row.createdAt).toLocaleString()}>
                  {formatWhen(row.createdAt)}
                </div>
              {:else if col.id === "category"}
                <div class="td type" role="gridcell"><span class="ellipsis">{row.category}</span></div>
              {:else if col.id === "destDir"}
                <div class="td" role="gridcell" title={row.destDir}>
                  <span class="ellipsis">{row.destDir}</span>
                </div>
              {/if}
            {/each}
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

{#if headerMenu}
  <ColumnMenu
    {...headerMenu}
    {columns}
    shown={visibleCols.map((c) => c.id)}
    onChange={onColumnsChange}
    onClose={() => (headerMenu = null)}
  />
{/if}

{#if rowMenu}
  {@const ids = selectedIds()}
  <Menu
    x={rowMenu.x}
    y={rowMenu.y}
    label={ids.length > 1 ? `Actions for ${ids.length} downloads` : "Actions"}
    items={commandsFor(selectedRows(), ids, actions, work)}
    onClose={() => (rowMenu = null)}
  />
{/if}

<style>
  .table-viewport {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    overflow: auto;
    background: var(--bg-surface);
    scroll-padding-block-start: var(--header-h);
  }
  .table-viewport:focus-visible {
    outline-offset: -2px;
  }
  .table-inner {
    position: relative;
  }
  .table-header {
    position: sticky;
    top: 0;
    z-index: 2;
    display: grid;
    align-items: center;
    height: var(--header-h);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    user-select: none;
  }
  .th {
    position: relative;
    display: flex;
    align-items: center;
    height: 100%;
    padding: 0 10px;
    overflow: hidden;
    white-space: nowrap;
  }
  .th.num {
    justify-content: flex-end;
  }
  .sort-btn {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    height: 24px;
    padding: 0;
    border: 0;
    background: transparent;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }
  .sort-btn:hover,
  .th[aria-sort] .sort-btn {
    color: var(--text-primary);
  }
  .sort-btn:focus-visible {
    outline-offset: -2px;
  }
  .resize-handle {
    position: absolute;
    top: 0;
    right: -3px;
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
    display: grid;
    align-items: center;
    width: 100%;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    contain: layout style;
    cursor: default;
    user-select: none;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.selected,
  .row.selected:hover {
    --track: var(--bg-surface);
    background: var(--bg-selected);
  }
  .table-viewport:focus .row.focused {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .row.above {
    box-shadow: inset 0 2px 0 var(--accent);
  }
  .row.under {
    box-shadow: inset 0 -2px 0 var(--accent);
  }
  .td {
    display: flex;
    align-items: center;
    min-width: 0;
    padding: 0 10px;
    overflow: hidden;
    white-space: nowrap;
  }
  .td.num {
    justify-content: flex-end;
  }
  .th:first-child,
  .select-cell {
    justify-content: center;
    padding: 0;
  }
  .name-cell {
    gap: 10px;
    height: 100%;
  }
  .name-cell > :global(.icon) {
    flex: none;
    color: var(--text-muted);
  }
  .name {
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
  .quick {
    display: none;
  }
  .row:hover .quick {
    display: flex;
  }
  .status-cell {
    gap: 10px;
  }
  .type > span::first-letter {
    text-transform: uppercase;
  }
  .empty-state {
    padding: 56px var(--sp-4);
    color: var(--text-muted);
    text-align: center;
  }
  .th.end {
    justify-content: center;
    padding: 0;
  }
</style>
