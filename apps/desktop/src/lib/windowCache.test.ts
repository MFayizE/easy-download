import { describe, expect, it } from "vitest";
import type { DownloadRow } from "./types";
import {
  createSelection,
  FrameProgressCoalescer,
  isRowSelected,
  moveColumn,
  selectAllMatching,
  selectedCount,
  selectRange,
  selectSingle,
  sortLoadedRows,
  toggleSelect,
  WindowedRowCache,
} from "./windowCache";

function makeRow(i: number, overrides: Partial<DownloadRow> = {}): DownloadRow {
  return {
    id: `dl-${String(i).padStart(5, "0")}`,
    state: "Completed",
    url: `https://example.com/file-${i}.bin`,
    filename: `file-${String(i).padStart(5, "0")}.bin`,
    destDir: "/downloads",
    totalBytes: 1_000_000 + i,
    downloadedBytes: 1_000_000 + i,
    category: "Other",
    filePresence: "Present",
    errorCode: null,
    createdAt: 1000 + i,
    updatedAt: 2000 + i,
    completedAt: 2000 + i,
    ...overrides,
  };
}

describe("WindowedRowCache", () => {
  it("evicts rows outside ±3 viewport heights while keeping selected IDs pinned", () => {
    const cache = new WindowedRowCache();
    cache.reset(
      Array.from({ length: 500 }, (_, i) => makeRow(i)),
      "cursor-500",
    );
    expect(cache.size).toBe(500);

    const pinned = new Set(["dl-00001", "dl-00499"]);
    const evicted = cache.evictOutside(200, 220, 20, pinned);
    expect(evicted).toBeGreaterThan(200);
    // Keep window: [200 - 60, 220 + 60] = [140, 280] -> 141 rows + 2 pinned = 143
    expect(cache.rows.has("dl-00001")).toBe(true);
    expect(cache.rows.has("dl-00499")).toBe(true);
    expect(cache.rows.has("dl-00210")).toBe(true);
    expect(cache.rows.has("dl-00050")).toBe(false);
    expect(cache.size).toBe(143);
  });

  it("coalesces ProgressBatch frames (latest wins) and flushes 50 items in < 4 ms", () => {
    const coalescer = new FrameProgressCoalescer();
    const cache = new WindowedRowCache();
    cache.reset(
      Array.from({ length: 50 }, (_, i) => makeRow(i, { state: "Running", downloadedBytes: 0 })),
      null,
    );

    coalescer.push({
      seq: 1,
      tsMs: 100,
      globalBps: 50,
      items: Array.from({ length: 50 }, (_, i) => ({
        id: `dl-${String(i).padStart(5, "0")}`,
        downloadedBytes: 100,
        totalBytes: 10_000,
        speedBps: 10,
        etaSecs: 99,
        activeWorkers: 2,
        protocol: "h1",
      })),
    });
    coalescer.push({
      seq: 2,
      tsMs: 150,
      globalBps: 100_000_000,
      items: Array.from({ length: 50 }, (_, i) => ({
        id: `dl-${String(i).padStart(5, "0")}`,
        downloadedBytes: 500 + i,
        totalBytes: 10_000,
        speedBps: 2_000_000,
        etaSecs: 5,
        activeWorkers: 4,
        protocol: "h2",
      })),
    });

    const t0 = performance.now();
    const drained = coalescer.drain();
    const touched = cache.applyProgress(drained);
    const elapsedMs = performance.now() - t0;

    expect(drained.length).toBe(50);
    expect(touched.length).toBe(50);
    expect(cache.rows.get("dl-00000")?.downloadedBytes).toBe(500);
    expect(cache.rows.get("dl-00000")?.protocol).toBe("h2");
    expect(elapsedMs).toBeLessThan(4);
  });

  it("supports Lagged clear without applying stale frames", () => {
    const coalescer = new FrameProgressCoalescer();
    coalescer.push({
      seq: 10,
      tsMs: 1,
      globalBps: 999,
      items: [
        {
          id: "dl-00000",
          downloadedBytes: 42,
          totalBytes: 100,
          speedBps: 999,
          etaSecs: 1,
          activeWorkers: 1,
          protocol: "h2",
        },
      ],
    });
    expect(coalescer.pendingCount).toBe(1);
    coalescer.clear();
    expect(coalescer.pendingCount).toBe(0);
    expect(coalescer.drain()).toEqual([]);
  });
});

describe("SelectionState", () => {
  it("handles single, ctrl-toggle, shift-range, and Ctrl+A filter-selection token", () => {
    const rows = Array.from({ length: 10 }, (_, i) => makeRow(i));
    const cache = new WindowedRowCache();
    cache.reset(rows, null);

    let sel = createSelection();
    expect(selectedCount(sel, 50_000)).toBe(0);
    sel = selectSingle("dl-00002", 2);
    expect(isRowSelected(sel, "dl-00002")).toBe(true);
    expect(selectedCount(sel, 50_000)).toBe(1);

    sel = toggleSelect(sel, "dl-00005", 5);
    expect(selectedCount(sel, 50_000)).toBe(2);

    sel = selectRange(sel, cache.order, 8, cache.rows);
    expect(selectedCount(sel, 50_000)).toBe(4); // 5, 6, 7, 8

    sel = selectAllMatching();
    expect(selectedCount(sel, 50_000)).toBe(50_000);
    expect(sel.ids.size).toBe(0); // O(1) memory token!
    sel = toggleSelect(sel, "dl-00003", 3);
    expect(isRowSelected(sel, "dl-00003")).toBe(false);
    expect(isRowSelected(sel, "dl-00004")).toBe(true);
    expect(selectedCount(sel, 50_000)).toBe(49_999);
  });
});

describe("sortLoadedRows & moveColumn", () => {
  it("sorts loaded rows cleanly and reorders columns", () => {
    const rows = [
      makeRow(0, { filename: "z.iso", totalBytes: 100 }),
      makeRow(1, { filename: "a.iso", totalBytes: 500 }),
    ];
    expect(sortLoadedRows(rows, { field: "filename", dir: "asc" }).map((r) => r.filename)).toEqual([
      "a.iso",
      "z.iso",
    ]);
    expect(sortLoadedRows(rows, { field: "totalBytes", dir: "desc" }).map((r) => r.totalBytes)).toEqual([
      500,
      100,
    ]);
    const cols = [{ id: "a" }, { id: "b" }, { id: "c" }];
    expect(moveColumn(cols, "c", "a").map((c) => c.id)).toEqual(["c", "a", "b"]);
  });
});
