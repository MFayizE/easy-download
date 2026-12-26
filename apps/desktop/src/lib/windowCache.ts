import type { DownloadRow, DownloadState, ProgressItemView, ProgressPayload, SortPref } from "./types";

export const PAGE_SIZE = 500;
export const VIEWPORT_EVICT_MULTIPLIER = 3;

/**
 * Pure sparse windowed cache (MASTER §5.2): keeps only rows within ±3 viewport heights
 * of the active scroll range plus explicitly selected IDs. Never retains 50,000 objects.
 */
export class WindowedRowCache {
  readonly rows = new Map<string, DownloadRow>();
  order: string[] = [];
  nextCursor: string | null = null;
  private indexById = new Map<string, number>();

  reset(items: DownloadRow[], nextCursor: string | null): void {
    this.rows.clear();
    this.indexById.clear();
    this.order = [];
    for (let i = 0; i < items.length; i += 1) {
      const row = items[i];
      if (!row) continue;
      this.rows.set(row.id, row);
      this.order.push(row.id);
      this.indexById.set(row.id, i);
    }
    this.nextCursor = nextCursor;
  }

  appendPage(items: DownloadRow[], nextCursor: string | null): void {
    for (const row of items) {
      if (!this.indexById.has(row.id)) {
        this.indexById.set(row.id, this.order.length);
        this.order.push(row.id);
      }
      this.rows.set(row.id, row);
    }
    this.nextCursor = nextCursor;
  }

  /** Takes downloads out of the list, also those whose row is not in memory. */
  remove(ids: readonly string[]): void {
    const gone = new Set(ids);
    this.order = this.order.filter((id) => !gone.has(id));
    this.indexById = new Map(this.order.map((id, i) => [id, i]));
    for (const id of ids) this.rows.delete(id);
  }

  getAt(index: number): DownloadRow | undefined {
    const id = this.order[index];
    return id ? this.rows.get(id) : undefined;
  }

  indexOf(id: string): number {
    return this.indexById.get(id) ?? -1;
  }

  /**
   * Patches only existing cached rows matching IDs in `items` and returns the IDs modified.
   * Never allocates arrays or objects for off-screen/unloaded IDs.
   */
  applyProgress(items: ProgressItemView[]): string[] {
    const touched: string[] = [];
    for (const p of items) {
      const existing = this.rows.get(p.id);
      if (!existing) continue;
      existing.downloadedBytes = p.downloadedBytes;
      if (p.totalBytes !== null) existing.totalBytes = p.totalBytes;
      existing.speedBps = p.speedBps;
      existing.etaSecs = p.etaSecs;
      existing.protocol = p.protocol;
      touched.push(p.id);
    }
    return touched;
  }

  /** Evicts cached row objects outside `[visibleStart - margin, visibleEnd + margin]` unless pinned. */
  evictOutside(
    visibleStart: number,
    visibleEnd: number,
    viewportRows: number,
    pinnedIds: Iterable<string>,
  ): number {
    const margin = Math.max(20, Math.ceil(viewportRows * VIEWPORT_EVICT_MULTIPLIER));
    const keepStart = Math.max(0, visibleStart - margin);
    const keepEnd = Math.min(this.order.length - 1, visibleEnd + margin);
    const pinned = new Set(pinnedIds);
    let evicted = 0;
    for (const id of this.rows.keys()) {
      if (pinned.has(id)) continue;
      const idx = this.indexById.get(id);
      if (idx === undefined || idx < keepStart || idx > keepEnd) {
        this.rows.delete(id);
        evicted += 1;
      }
    }
    return evicted;
  }

  get size(): number {
    return this.rows.size;
  }
}

/**
 * Coalesces multiple `ProgressBatch` frames into a single latest-per-ID map before flushing
 * on `requestAnimationFrame` (< 4 ms per 50-item batch).
 */
export class FrameProgressCoalescer {
  private pending = new Map<string, ProgressItemView>();
  lastSeq = 0;
  lastGlobalBps = 0;

  push(payload: ProgressPayload): void {
    this.lastSeq = payload.seq;
    this.lastGlobalBps = payload.globalBps;
    for (const item of payload.items) {
      this.pending.set(item.id, item);
    }
  }

  drain(): ProgressItemView[] {
    if (this.pending.size === 0) return [];
    const out = Array.from(this.pending.values());
    this.pending.clear();
    return out;
  }

  clear(): void {
    this.pending.clear();
  }

  get pendingCount(): number {
    return this.pending.size;
  }
}

/**
 * Memory-bounded selection state supporting `Ctrl+A` filter-selection token
 * (never allocates 50,000 IDs in JS memory).
 */
export interface SelectionState {
  ids: Set<string>;
  anchorIndex: number | null;
  allMatching: boolean;
  excludedIds: Set<string>;
}

export function createSelection(): SelectionState {
  return {
    ids: new Set(),
    anchorIndex: null,
    allMatching: false,
    excludedIds: new Set(),
  };
}

export function isRowSelected(sel: SelectionState, id: string): boolean {
  if (sel.allMatching) return !sel.excludedIds.has(id);
  return sel.ids.has(id);
}

export function selectSingle(id: string, index: number): SelectionState {
  return {
    ids: new Set([id]),
    anchorIndex: index,
    allMatching: false,
    excludedIds: new Set(),
  };
}

export function toggleSelect(sel: SelectionState, id: string, index: number): SelectionState {
  if (sel.allMatching) {
    const excluded = new Set(sel.excludedIds);
    if (excluded.has(id)) excluded.delete(id);
    else excluded.add(id);
    return { ...sel, excludedIds: excluded, anchorIndex: index };
  }
  const next = new Set(sel.ids);
  if (next.has(id)) next.delete(id);
  else next.add(id);
  return { ids: next, anchorIndex: index, allMatching: false, excludedIds: new Set() };
}

export function selectRange(
  sel: SelectionState,
  order: readonly string[],
  targetIndex: number,
  loadedRows: ReadonlyMap<string, DownloadRow>,
): SelectionState {
  const anchor = sel.anchorIndex ?? targetIndex;
  const lo = Math.max(0, Math.min(anchor, targetIndex));
  const hi = Math.min(order.length - 1, Math.max(anchor, targetIndex));
  const next = new Set<string>();
  for (let i = lo; i <= hi; i += 1) {
    const id = order[i];
    if (id && loadedRows.has(id)) next.add(id);
  }
  return { ids: next, anchorIndex: anchor, allMatching: false, excludedIds: new Set() };
}

export function selectAllMatching(): SelectionState {
  return {
    ids: new Set(),
    anchorIndex: 0,
    allMatching: true,
    excludedIds: new Set(),
  };
}

export function selectedCount(sel: SelectionState, totalCount: number): number {
  if (sel.allMatching) return Math.max(0, totalCount - sel.excludedIds.size);
  return sel.ids.size;
}

/** What needs the user or changes now comes first when the list is sorted by status. */
const STATE_ORDER: readonly DownloadState[] = [
  "Running",
  "Finalizing",
  "Verifying",
  "Probing",
  "AwaitingRefresh",
  "Failed",
  "Queued",
  "Paused",
  "Completed",
  "Cancelled",
];
const partDone = (row: DownloadRow): number =>
  row.totalBytes ? row.downloadedBytes / row.totalBytes : 0;

/** Client-side sort strictly for small loaded windows (`<= 500` rows). */
export function sortLoadedRows(rows: DownloadRow[], sort: SortPref): DownloadRow[] {
  if (rows.length > PAGE_SIZE) return rows;
  const dir = sort.dir === "asc" ? 1 : -1;
  return [...rows].sort((a, b) => {
    switch (sort.field) {
      case "filename":
        return a.filename.localeCompare(b.filename) * dir;
      case "totalBytes":
        return ((a.totalBytes ?? -1) - (b.totalBytes ?? -1)) * dir;
      case "speedBps":
        return ((a.speedBps ?? 0) - (b.speedBps ?? 0)) * dir;
      case "state":
        return (
          (STATE_ORDER.indexOf(b.state) - STATE_ORDER.indexOf(a.state) ||
            partDone(a) - partDone(b)) * dir
        );
      case "linePlace":
        return ((a.linePlace ?? 1e9) - (b.linePlace ?? 1e9)) * dir;
      case "category":
        return a.category.localeCompare(b.category) * dir;
      case "createdAt":
      default:
        return (a.createdAt - b.createdAt) * dir;
    }
  });
}

export function moveColumn<T extends { id: string }>(
  cols: T[],
  fromId: string,
  toId: string,
): T[] {
  if (fromId === toId) return cols;
  const fromIdx = cols.findIndex((c) => c.id === fromId);
  const toIdx = cols.findIndex((c) => c.id === toId);
  if (fromIdx < 0 || toIdx < 0) return cols;
  const next = [...cols];
  const [moved] = next.splice(fromIdx, 1);
  if (moved !== undefined) next.splice(toIdx, 0, moved);
  return next;
}
