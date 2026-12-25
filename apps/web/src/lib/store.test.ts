import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "./api";
import { applyEvent, matchesFilter, toRow, Workspace } from "./store.svelte";
import type { DownloadSummary, Row } from "./types";

const summary = (id: string, over: Partial<DownloadSummary> = {}): DownloadSummary => ({
  id,
  state: "Running",
  original_url: `https://example.com/${id}`,
  filename: `${id}.bin`,
  dest_dir: "/d",
  downloaded_bytes: 0,
  category: "General",
  created_at: 1,
  updated_at: 1,
  ...over,
});

function table(...ids: string[]): { rows: Row[]; index: Map<string, number> } {
  const rows = ids.map((id) => toRow(summary(id)));
  return { rows, index: new Map(rows.map((r, i) => [r.id, i])) };
}

describe("applyEvent reducer", () => {
  it("patches only the rows named in a ProgressBatch, immutably", () => {
    const { rows, index } = table("a", "b");
    const next = applyEvent(rows, index, {
      type: "ProgressBatch",
      seq: 1,
      ts_ms: 1,
      global_bps: 10,
      items: [{ id: "b", downloaded_bytes: 500, total_bytes: 1000, speed_bps: 99, eta_secs: 5, protocol: "h2" }],
    });
    expect(next).not.toBe(rows);
    expect(next[0]).toBe(rows[0]);
    expect(next[1]).toMatchObject({ downloaded_bytes: 500, total_bytes: 1000, speed_bps: 99, eta_secs: 5, protocol: "h2" });
    expect(rows[1]?.downloaded_bytes).toBe(0);
  });

  it("returns the same array for unknown ids and unrelated events", () => {
    const { rows, index } = table("a");
    expect(applyEvent(rows, index, { type: "ProgressBatch", seq: 1, ts_ms: 1, global_bps: 0, items: [{ id: "zz", downloaded_bytes: 1, speed_bps: 1 }] })).toBe(rows);
    expect(applyEvent(rows, index, { type: "StateChanged", id: "zz", from: "Queued", to: "Running", ts_ms: 1 })).toBe(rows);
    expect(applyEvent(rows, index, { type: "SmartRefreshRequired" })).toBe(rows);
    expect(applyEvent(rows, index, { type: "Lagged", missed: 3 })).toBe(rows);
  });

  it("applies StateChanged, Completed and DownloadFailed", () => {
    const { rows, index } = table("a");
    const paused = applyEvent(rows, index, { type: "StateChanged", id: "a", from: "Running", to: "Paused", ts_ms: 1 });
    expect(paused[0]?.state).toBe("Paused");
    expect(paused[0]?.speed_bps).toBe(0);
    const done = applyEvent(paused, index, { type: "Completed", id: "a", final_path: "/d/a.bin", total_bytes: 42, blake3_hex: "x" });
    expect(done[0]).toMatchObject({ state: "Completed", downloaded_bytes: 42, total_bytes: 42, final_path: "/d/a.bin" });
    const failed = applyEvent(done, index, { type: "DownloadFailed", id: "a", code: "NETWORK", message: "m", retryable: true });
    expect(failed[0]).toMatchObject({ state: "Failed", error_code: "NETWORK" });
  });

  it("filters by state group and category", () => {
    const r = toRow(summary("a", { state: "Paused", category: "Video" }));
    expect(matchesFilter(r, "all", null)).toBe(true);
    expect(matchesFilter(r, "paused", null)).toBe(true);
    expect(matchesFilter(r, "active", null)).toBe(false);
    expect(matchesFilter(r, "all", "Video")).toBe(true);
    expect(matchesFilter(r, "all", "Audio")).toBe(false);
    expect(matchesFilter(toRow(summary("b", { state: "Cancelled" })), "failed", null)).toBe(true);
  });
});

describe("counts", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("follow a new state at once, without a request", async () => {
    class Socket {
      static last: Socket | null = null;
      onmessage: (message: { data: string }) => void = () => {};
      constructor() {
        Socket.last = this;
      }
      close() {}
    }
    vi.stubGlobal("WebSocket", Socket);
    vi.spyOn(api, "list").mockResolvedValue({ items: [summary("a"), summary("b", { state: "Paused" })] });
    const stats = vi.spyOn(api, "stats").mockResolvedValue({
      counts_by_state: { Running: 1, Paused: 1 },
      counts_by_category: {},
      global_bps: 0,
      active: 1,
      queued: 0,
    });
    const store = new Workspace();
    store.start("control");
    await store.resync();
    const asked = stats.mock.calls.length;

    const event = { type: "StateChanged", id: "a", from: "Running", to: "Paused", ts_ms: 1 };
    Socket.last?.onmessage({ data: JSON.stringify(event) });

    expect([store.count("active"), store.count("paused"), store.count("all")]).toEqual([0, 2, 2]);
    expect(stats).toHaveBeenCalledTimes(asked);
    store.stop();
  });
});
