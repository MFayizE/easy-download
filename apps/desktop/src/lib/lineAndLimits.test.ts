/** The waiting line, the own speed limit of a download, plain FTP and the own network. */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockActions, noWork } from "./__fixtures__/details";
import AddUrlDialog from "./components/dialogs/AddUrlDialog.svelte";
import ChangeDialog from "./components/dialogs/ChangeDialog.svelte";
import DownloadTable from "./components/list/DownloadTable.svelte";
import { Deck } from "./deck.svelte";
import { Notices } from "./notices.svelte";
import { Preferences } from "./preferences.svelte";
import { lineNote } from "./queues";
import { commandsFor } from "./rowActions";
import { isOwnNetwork } from "./smartAdd";
import { DEFAULT_COLUMN_PREFS, type DownloadRow, type LinePlace } from "./types";
import { createSelection, type SelectionState } from "./windowCache";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

let answers: Record<string, (args: never) => unknown>;
const sent = (command: string) =>
  invokeMock.mock.calls.filter(([name]) => name === command).map(([, payload]) => payload?.args);
const button = (name: string | RegExp) => screen.getByRole("button", { name });

const row = (id: string, over: Partial<DownloadRow> = {}): DownloadRow => ({
  id,
  state: "Queued",
  url: `https://example.com/${id}.iso`,
  filename: `${id}.iso`,
  destDir: "D:/Downloads",
  totalBytes: 1000,
  downloadedBytes: 0,
  category: "General",
  filePresence: "NotFinalized",
  errorCode: null,
  createdAt: 1,
  updatedAt: 1,
  completedAt: null,
  ...over,
});

beforeEach(() => {
  answers = {
    get_recent_folders: () => [],
    search_history: () => ({ items: [] }),
    add_url: () => ({ id: "new", state: "Queued", duplicateOf: null }),
    enqueue_torrent: () => ({ id: "new", state: "Queued", duplicateOf: null }),
  };
  invokeMock.mockImplementation(async (name: string, payload?: { args: never }) =>
    answers[name]?.(payload?.args as never),
  );
});
afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

describe("the waiting line", () => {
  let line: DownloadRow[];
  let deck: Deck;

  beforeEach(async () => {
    // The newest first, as the daemon gives them; their places are the other way round.
    line = ["c", "b", "a"].map((id, i) => row(id, { linePlace: 3 - i, createdAt: 3 - i }));
    answers.list_downloads = () => ({ items: line.map((r) => ({ ...r })), nextCursor: null });
    answers.get_stats = () => ({
      countsByState: { Queued: line.length },
      countsByCategory: {},
      globalBps: 0,
      active: 0,
      queued: line.length,
    });
    const prefs = new Preferences();
    deck = new Deck(prefs, new Notices(prefs));
    await deck.refresh();
  });
  afterEach(() => deck.destroy());

  it("is what “Queued” shows, until a column sorts it", async () => {
    expect(deck.rowOrder).toEqual(["c", "b", "a"]);
    expect(deck.canArrange).toBe(false);
    deck.setFilter("Queued");
    await waitFor(() => expect(deck.rowOrder).toEqual(["a", "b", "c"]));
    expect(deck.canArrange).toBe(true);
    deck.setSort({ field: "createdAt", dir: "desc" });
    expect(deck.rowOrder).toEqual(["c", "b", "a"]);
    expect(deck.canArrange).toBe(false);
  });

  it("cannot be moved while a filter hides a part of it", async () => {
    deck.setFilter("Queued");
    await waitFor(() => expect(deck.canArrange).toBe(true));
    deck.toggleCategory("Video", false);
    expect(deck.canArrange).toBe(false);
  });

  it("keeps the order of several downloads that move together", async () => {
    await deck.arrange(["b", "c"], "first");
    await deck.arrange(["b", "c"], { before: "a" });
    expect(sent("resume_download")).toEqual([
      { id: "c", place: "first" },
      { id: "b", place: "first" },
      { id: "b", place: { before: "a" } },
      { id: "c", place: { before: "a" } },
    ]);
  });

  it("reads the places again when one leaves the line", async () => {
    await deck.loadStats();
    const before = sent("list_downloads").length;
    deck.event({ type: "state_changed", id: "a", from: "Queued", to: "Running", tsMs: 1 });
    await waitFor(() => expect(sent("list_downloads").length).toBeGreaterThan(before));
  });

  it("says the place in words", () => {
    expect(lineNote(row("a", { linePlace: 1 }))).toEqual(["Next in line"]);
    expect(lineNote(row("a", { linePlace: 4, maxBps: 2_000_000 }))).toEqual([
      "Number 4 in line",
      "At most 2.0 MB/s",
    ]);
    expect(lineNote(row("a", { state: "Running", linePlace: null }))).toEqual([]);
    expect(lineNote(row("a", { state: "Completed", maxBps: 5 }))).toEqual([]);
  });
});

describe("moving rows", () => {
  const ids = ["a", "b", "c", "d"];

  beforeEach(() => {
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
      },
    );
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  function table(canArrange: boolean, selected: string[] = [], focusedIndex = 0) {
    const arrange = vi.fn<(ids: string[], place: LinePlace) => void>();
    const selection: SelectionState = { ...createSelection(), ids: new Set(selected) };
    render(DownloadTable, {
      rowOrder: ids,
      rowMap: new Map(ids.map((id, i) => [id, row(id, { linePlace: i + 1 })])),
      totalCount: ids.length,
      rowHeight: 46,
      columns: DEFAULT_COLUMN_PREFS,
      sort: { field: "linePlace", dir: "asc" },
      canArrange,
      selection,
      focusedIndex,
      emptyMessage: "",
      work: noWork(),
      onSelectionChange: vi.fn(),
      onFocusIndexChange: vi.fn(),
      onSortChange: vi.fn(),
      onColumnsChange: vi.fn(),
      onNeedMore: vi.fn(),
      actions: { ...mockActions(), arrange },
    });
    return arrange;
  }
  const line = (id: string) => document.getElementById(`dl-row-${id}`) as HTMLElement;
  async function drag(from: string, to: string) {
    await fireEvent.dragStart(line(from));
    await fireEvent.dragOver(line(to));
    await fireEvent.drop(line(to));
    await fireEvent.dragEnd(line(from));
  }

  it("goes above a row on the way up, and below it on the way down", async () => {
    const arrange = table(true);
    await drag("c", "a");
    expect(arrange).toHaveBeenLastCalledWith(["c"], { before: "a" });
    await drag("a", "b");
    expect(arrange).toHaveBeenLastCalledWith(["a"], { before: "c" });
    await drag("a", "d");
    expect(arrange).toHaveBeenLastCalledWith(["a"], "last");
  });

  it("takes the other selected rows along", async () => {
    const arrange = table(true, ["b", "d"]);
    await drag("d", "a");
    expect(arrange).toHaveBeenLastCalledWith(["b", "d"], { before: "a" });
  });

  it("works with the keyboard", async () => {
    const arrange = table(true, [], 1);
    const grid = screen.getByRole("grid");
    await fireEvent.keyDown(grid, { key: "ArrowUp", altKey: true });
    expect(arrange).toHaveBeenLastCalledWith(["b"], { before: "a" });
    await fireEvent.keyDown(grid, { key: "ArrowDown", altKey: true });
    expect(arrange).toHaveBeenLastCalledWith(["b"], { before: "d" });
  });

  it("does nothing in a list that is not the line", async () => {
    const arrange = table(false);
    expect(line("a").getAttribute("draggable")).toBe("false");
    await drag("c", "a");
    await fireEvent.keyDown(screen.getByRole("grid"), { key: "ArrowDown", altKey: true });
    expect(arrange).not.toHaveBeenCalled();
  });
});

describe("the menu", () => {
  const labels = (rows: DownloadRow[]) =>
    commandsFor(rows, rows.map((r) => r.id), mockActions(), noWork()).map((c) => c.label);

  it("offers places in the line only where they mean something", () => {
    expect(labels([row("a")])).toEqual(expect.arrayContaining(["Download first", "Download last"]));
    const paused = labels([row("a", { state: "Paused" })]);
    expect(paused).toContain("Download first");
    expect(paused).not.toContain("Download last");
    expect(labels([row("a", { state: "Running" })]).join()).not.toContain("Download first");
    expect(labels([row("a"), row("b")])).toContain("Download 2 first");
  });

  it("offers a speed limit for what is not complete", () => {
    expect(labels([row("a", { state: "Running" })])).toContain("Limit speed…");
    expect(labels([row("a", { state: "Completed" })]).join()).not.toContain("Limit speed");
  });
});

describe("the speed limit of a download", () => {
  const open = (rows: DownloadRow[]) => {
    const onClose = vi.fn();
    render(ChangeDialog, { rows, onSaved: vi.fn(), onClose });
    return onClose;
  };

  it("shows the limit of now and changes it for every chosen download", async () => {
    const onClose = open([row("a", { maxBps: 500_000 }), row("b")]);
    const field = screen.getByLabelText("Speed limit for each in MB/s");
    expect(field).toHaveProperty("value", "0.5");
    await fireEvent.input(field, { target: { value: "2" } });
    await fireEvent.click(button("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(sent("resume_download")).toEqual([
      { id: "a", maxBps: 2_000_000 },
      { id: "b", maxBps: 2_000_000 },
    ]);
  });

  it("takes the limit away when the field is empty", async () => {
    open([row("a", { maxBps: 500_000 })]);
    await fireEvent.input(screen.getByLabelText("Speed limit in MB/s"), { target: { value: "" } });
    await fireEvent.click(button("Save"));
    await waitFor(() => expect(sent("resume_download")).toEqual([{ id: "a", maxBps: 0 }]));
  });

  it("stays open when it does not work", async () => {
    answers.resume_download = () => {
      throw { message: "The download is gone." };
    };
    const onClose = open([row("a")]);
    await fireEvent.click(button("Save"));
    expect((await screen.findByRole("alert")).textContent).toBe("The download is gone.");
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("adding", () => {
  const open = (initialText: string) =>
    render(AddUrlDialog, { initialText, onClose: vi.fn(), onAdded: vi.fn() });
  const add = () => fireEvent.click(button("Add download"));

  it("limits the speed of a new download", async () => {
    open("https://example.com/a.iso");
    await fireEvent.input(screen.getByLabelText(/Speed limit in MB\/s/), { target: { value: "1.5" } });
    await add();
    await waitFor(() =>
      expect(sent("resume_download")).toEqual([{ id: "new", maxBps: 1_500_000 }]),
    );
  });

  it("asks before it uses a connection without protection", async () => {
    open("ftp://example.com/a.iso");
    await add();
    expect((await screen.findByRole("alert")).textContent).toContain("Allow the unprotected");
    expect(sent("add_url")).toEqual([]);
    await fireEvent.click(screen.getByLabelText(/ftp:\/\/ protects nothing/));
    await add();
    await waitFor(() => expect(sent("add_url")).toMatchObject([{ allowPlaintextFtp: true }]));
  });

  it("does not ask for a protected one", () => {
    open("ftps://example.com/a.iso");
    expect(screen.queryByLabelText(/protects nothing/)).toBeNull();
  });

  it("allows the own network when the address itself is there, and says so", async () => {
    open("http://192.168.1.5/film.mkv");
    expect(screen.getByText(/in your own network/)).toBeTruthy();
    expect(screen.queryByLabelText(/such as a NAS/)).toBeNull();
    await add();
    await waitFor(() => expect(sent("add_url")).toMatchObject([{ allowPrivateNetwork: true }]));
  });

  it("asks for it when the address is a public name", async () => {
    open("https://nas.example.com/film.mkv");
    await add();
    await waitFor(() => expect(sent("add_url")).toHaveLength(1));
    expect(sent("add_url")[0]).not.toHaveProperty("allowPrivateNetwork");
    cleanup();
    open("https://nas.example.com/film.mkv");
    await fireEvent.click(screen.getByLabelText(/such as a NAS/));
    await add();
    await waitFor(() => expect(sent("add_url")[1]).toMatchObject({ allowPrivateNetwork: true }));
  });
});

describe("the own network", () => {
  it.each([
    "http://192.168.1.5/a",
    "http://10.0.0.1:8080/a",
    "http://172.16.0.1/a",
    "http://172.31.255.1/a",
    "http://100.64.0.1/a",
    "http://127.0.0.1/a",
    "http://0x7f.1/a",
    "http://localhost:3000/a",
    "http://nas/a",
    "ftp://nas.local/a",
    "http://box.home.arpa/a",
    "sftp://user@[fd00::1]/a",
    "http://[::1]/a",
    "http://[fe80::1]/a",
  ])("has %s", (url) => {
    expect(isOwnNetwork(url)).toBe(true);
  });

  it.each([
    "https://example.com/a",
    "https://10.example.com/a",
    "https://192.168.1.5.example.com/a",
    "https://local.example.com/a",
    "http://172.32.0.1/a",
    "http://100.128.0.1/a",
    "http://169.254.169.254/a",
    "http://8.8.8.8/a",
    "http://[2001:4860::1]/a",
    "magnet:?xt=urn:btih:0123",
    "nothing",
  ])("does not have %s", (url) => {
    expect(isOwnNetwork(url)).toBe(false);
  });
});
