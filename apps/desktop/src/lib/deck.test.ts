import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Deck } from "./deck.svelte";
import { api } from "./ipc";
import { Notices } from "./notices.svelte";
import { Preferences } from "./preferences.svelte";
import type { DiscreteEventView, DownloadRow, DownloadState, StatsView } from "./types";

const row = (id: string, state: DownloadState = "Running", createdAt = 1): DownloadRow => ({
  id,
  state,
  url: `https://example.com/${id}`,
  filename: `${id}.iso`,
  destDir: "D:/Downloads",
  totalBytes: 1000,
  downloadedBytes: 10,
  category: "General",
  filePresence: "NotFinalized",
  errorCode: null,
  createdAt,
  updatedAt: 1,
  completedAt: null,
});

/** What the daemon has. */
let daemon: DownloadRow[] = [];
let deck: Deck;

const stats = (): StatsView => {
  const countsByState: Record<string, number> = {};
  for (const { state } of daemon) countsByState[state] = (countsByState[state] ?? 0) + 1;
  return { countsByState, countsByCategory: {}, globalBps: 0, active: 0, queued: 0 };
};
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

beforeEach(async () => {
  daemon = [row("b", "Running", 2), row("a", "Running", 1)];
  vi.spyOn(api, "getStats").mockImplementation(async () => stats());
  vi.spyOn(api, "listDownloads").mockImplementation(async ({ state } = {}) => ({
    items: daemon.filter((r) => !state || r.state === state).map((r) => ({ ...r })),
    nextCursor: null,
  }));
  const prefs = new Preferences();
  deck = new Deck(prefs, new Notices(prefs));
  await deck.refresh();
});

afterEach(() => {
  deck.destroy();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("downloads that another program adds", () => {
  const started: DiscreteEventView = {
    type: "state_changed",
    id: "c",
    from: "Queued",
    to: "Running",
    tsMs: 1,
  };

  it("appear with the first event about them", async () => {
    daemon = [row("c", "Running", 3), ...daemon];
    deck.event(started);
    await settled();
    expect(deck.rowOrder).toEqual(["c", "b", "a"]);
    expect(deck.rowMap.get("c")?.filename).toBe("c.iso");
  });

  it("appear with the next counters when no event tells of them", async () => {
    daemon = [row("c", "Paused", 3), ...daemon];
    await deck.loadStats();
    await settled();
    expect(deck.rowOrder).toEqual(["c", "b", "a"]);
  });

  it("appear in the view that they move to", async () => {
    deck.setFilter("Completed");
    await settled();
    expect(deck.rowOrder).toEqual([]);
    daemon = [row("b", "Completed", 2), row("a", "Running", 1)];
    deck.event({ type: "completed", id: "b", totalBytes: 1000, blake3Hex: "" });
    await settled();
    expect(deck.rowOrder).toEqual(["b"]);
  });

  it("leave the keyboard cursor on its download", async () => {
    deck.focusedIndex = 1;
    expect(deck.targets()).toEqual(["a"]);
    daemon = [row("c", "Running", 3), ...daemon];
    deck.event(started);
    await settled();
    expect(deck.targets()).toEqual(["a"]);
  });

  it("do not bring back rows whose removal can still be undone", async () => {
    vi.spyOn(api, "deleteDownload").mockResolvedValue(undefined);
    deck.remove(["a"]);
    daemon = [row("c", "Running", 3), ...daemon];
    deck.event(started);
    await settled();
    expect(deck.rowOrder).toEqual(["c", "b"]);
    deck.undoRemoval();
    await settled();
    expect(deck.rowOrder).toEqual(["c", "b", "a"]);
  });
});

it("reads the list only when there is something new", async () => {
  const list = vi.mocked(api.listDownloads);
  list.mockClear();
  deck.event({ type: "state_changed", id: "a", from: "Running", to: "Paused", tsMs: 1 });
  await deck.loadStats();
  await settled();
  expect(list).not.toHaveBeenCalled();
});

it("ignores the answer to an older request", async () => {
  let answerOld: (page: { items: DownloadRow[]; nextCursor: null }) => void = () => {};
  vi.mocked(api.listDownloads).mockImplementationOnce(
    () => new Promise((resolve) => (answerOld = resolve)),
  );
  const old = deck.load();
  await deck.load();
  answerOld({ items: [], nextCursor: null });
  await old;
  expect(deck.rowOrder).toEqual(["b", "a"]);
});
