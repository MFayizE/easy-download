import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import AddUrlDialog from "./AddUrlDialog.svelte";
import { api, ApiError } from "./api";
import DetailPane from "./DetailPane.svelte";
import { receiptName, saveFile } from "./saveFile";
import type { DownloadDiagnostics, DownloadSummary, Row } from "./types";
import Workspace from "./Workspace.svelte";

const summary = (over: Partial<DownloadSummary> = {}): DownloadSummary => ({
  id: "1",
  state: "Paused",
  original_url: "https://example.com/setup.exe",
  filename: "setup.exe",
  dest_dir: "/srv/downloads",
  downloaded_bytes: 512,
  total_bytes: 1024,
  category: "programs",
  created_at: 1,
  updated_at: 1,
  ...over,
});
const row = (over: Partial<Row> = {}): Row => ({ ...summary(over), speed_bps: 0, eta_secs: null, protocol: null, ...over });

class NoSocket {
  static readonly OPEN = 1;
  readyState = 0;
  close() {}
  send() {}
  addEventListener() {}
  removeEventListener() {}
}

beforeEach(() => {
  vi.stubGlobal("WebSocket", NoSocket);
  // jsdom has no layout; without a height the table shows no row.
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(600);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function openWorkspace(items: DownloadSummary[], scope: "read" | "control" | "admin" = "control") {
  let list = items;
  vi.spyOn(api, "list").mockImplementation(async () => ({ items: list }));
  vi.spyOn(api, "stats").mockImplementation(async () => ({
    counts_by_state: Object.fromEntries(list.map((i) => [i.state, list.filter((o) => o.state === i.state).length])),
    counts_by_category: Object.fromEntries(list.map((i) => [i.category, list.filter((o) => o.category === i.category).length])),
    global_bps: 0,
    active: 0,
    queued: 0,
  }));
  const remove = vi.spyOn(api, "remove").mockImplementation(async (id) => {
    list = list.filter((i) => i.id !== id);
  });
  render(Workspace, { scope, onSignedOut: vi.fn() });
  await screen.findByRole("row", { name: new RegExp(items[0]!.filename) });
  return { remove };
}

describe("removing a download", () => {
  async function askToRemove() {
    const mocks = await openWorkspace([summary(), summary({ id: "2", filename: "other.zip", category: "archives" })]);
    await fireEvent.click(screen.getByRole("row", { name: /setup\.exe/ }));
    const button = screen.getByRole("button", { name: "Remove" });
    button.focus();
    await fireEvent.click(button);
    return { ...mocks, button, dialog: screen.getByRole("alertdialog", { name: "Remove this download?" }) };
  }

  it("asks first, names the file and says that files on disk stay", async () => {
    const { remove, dialog } = await askToRemove();
    expect(remove).not.toHaveBeenCalled();
    expect(dialog.textContent).toContain("setup.exe");
    const described = document.getElementById(dialog.getAttribute("aria-describedby")!)!;
    expect(described.textContent).toMatch(/Files on the server's disk are not deleted/);
    // The harmless answer has the focus.
    expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Keep" }));
  });

  it.each(["Keep", "Escape", "Close"])("sends nothing after %s and gives the focus back", async (how) => {
    const { remove, button, dialog } = await askToRemove();
    if (how === "Escape") await fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    else await fireEvent.click(within(dialog).getByRole("button", { name: how }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(remove).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(button);
  });

  it("removes the record, never the file, and moves the focus to the list", async () => {
    const { remove, dialog } = await askToRemove();
    await fireEvent.click(within(dialog).getByRole("button", { name: "Remove from list" }));
    await waitFor(() => expect(screen.queryByRole("row", { name: /setup\.exe/ })).toBeNull());
    expect(remove.mock.calls).toEqual([["1", false]]);
    expect(screen.queryByLabelText("Download details")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("grid", { name: "Downloads" })));
  });
});

describe("the list", () => {
  it("keeps the keyboard when the clicked row is scrolled away", async () => {
    await openWorkspace([summary(), summary({ id: "2", filename: "other.zip" })]);
    const row = screen.getByRole("row", { name: /setup\.exe/ });
    row.focus();
    await fireEvent.click(row);
    expect(document.activeElement).toBe(screen.getByRole("grid", { name: "Downloads" }));
  });
});

describe("dialogs", () => {
  it("keep Tab inside and give the focus back", async () => {
    await openWorkspace([summary()]);
    const add = screen.getByRole("button", { name: "Add" });
    add.focus();
    await fireEvent.click(add);
    const dialog = screen.getByRole("dialog", { name: "Add download" });
    expect(document.activeElement).toBe(within(dialog).getByLabelText("Links"));
    const close = within(dialog).getByRole("button", { name: "Close" });
    const last = within(dialog).getByRole("button", { name: "Add download" });
    // Nothing is added without a link, and the dialog says so.
    await fireEvent.click(last);
    expect(within(dialog).getByRole("alert").textContent).toBe("Enter a link first.");
    last.focus();
    await fireEvent.keyDown(last, { key: "Tab" });
    expect(document.activeElement).toBe(close);
    await fireEvent.keyDown(close, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(last);
    await fireEvent.keyDown(last, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(add);
  });

  it("keep only the refused links for a second attempt", async () => {
    const onAdd = vi.fn().mockResolvedValue(["https://b.example/2"]);
    const onClose = vi.fn();
    render(AddUrlDialog, { onAdd, onClose });
    const field = screen.getByLabelText("Links") as HTMLTextAreaElement;
    await fireEvent.input(field, { target: { value: "https://a.example/1\nhttps://b.example/2" } });
    await fireEvent.click(screen.getByRole("button", { name: "Add 2 downloads" }));
    expect((await screen.findByRole("alert")).textContent).toContain("1 of 2 could not be added");
    expect(field.value).toBe("https://b.example/2");
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("filters", () => {
  it("show counts, choose one state, and switch a category on and off", async () => {
    await openWorkspace([summary(), summary({ id: "2", filename: "other.zip", category: "archives", state: "Completed" })]);
    const queue = screen.getByRole("list", { name: "States" });
    const completed = await within(queue).findByRole("button", { name: /Completed\s*1/ });
    await fireEvent.click(completed);
    expect(completed.getAttribute("aria-current")).toBe("true");
    expect(screen.queryByRole("row", { name: /setup\.exe/ })).toBeNull();
    await fireEvent.click(within(queue).getByRole("button", { name: /^All downloads\s*2/ }));
    const programs = screen.getByRole("button", { name: /programs/ });
    await fireEvent.click(programs);
    expect(programs.getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByRole("row", { name: /other\.zip/ })).toBeNull();
    await fireEvent.click(programs);
    expect(screen.getByRole("row", { name: /other\.zip/ })).toBeTruthy();
  });

  it("a key that can only read gets no command", async () => {
    await openWorkspace([summary()], "read");
    expect(screen.getByText("view only")).toBeTruthy();
    await fireEvent.click(screen.getByRole("row", { name: /setup\.exe/ }));
    for (const name of ["Add", "Pause all", "Remove", "Resume", "Settings"]) expect(screen.queryByRole("button", { name })).toBeNull();
  });
});

const pane = (r: Row, onAct = vi.fn((run: () => Promise<unknown>) => void run())) => {
  render(DetailPane, { row: r, canControl: true, onAct, onRemove: vi.fn(), onClose: vi.fn() });
  return onAct;
};

it("puts a waiting download at the head of the line, and no other", async () => {
  const first = vi.spyOn(api, "downloadFirst").mockResolvedValue();
  pane(row({ state: "Queued" }));
  await fireEvent.click(screen.getByRole("button", { name: "Download first" }));
  expect(first).toHaveBeenCalledWith("1");
  cleanup();
  pane(row({ state: "Running" }));
  expect(screen.queryByRole("button", { name: "Download first" })).toBeNull();
});

describe("why is this slow", () => {
  const found: DownloadDiagnostics = {
    id: "1",
    state: "Running",
    cause: "server_per_conn_cap",
    evidence: { speed_bps: 400_000, connections: 4, max_connections: 8, bps_per_connection: 100_000 },
  };

  it("explains an active download with the measured numbers, and asks again", async () => {
    vi.useFakeTimers();
    const diagnostics = vi.spyOn(api, "diagnostics").mockResolvedValue(found);
    pane(row({ state: "Running" }));
    await vi.advanceTimersByTimeAsync(0);
    expect(screen.getByText("The server limits the speed of each connection.")).toBeTruthy();
    expect(screen.getByText(/4 of 8 connections, 100 KB\/s for each connection/)).toBeTruthy();
    expect(diagnostics).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(diagnostics).toHaveBeenCalledTimes(2);
    cleanup();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(diagnostics).toHaveBeenCalledTimes(2);
  });

  it("offers advice but no button that would lead nowhere", async () => {
    vi.spyOn(api, "diagnostics").mockResolvedValue({ ...found, cause: "user_speed_limit", action: "change_speed_limit", evidence: { limit_bps: 500_000 } });
    pane(row({ state: "Running" }));
    expect(await screen.findByText(/Your speed limit of 500 KB\/s holds it back/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Change speed limit" })).toBeNull();
  });

  it("asks nothing for a hidden page or for a download that is not active", async () => {
    vi.useFakeTimers();
    const diagnostics = vi.spyOn(api, "diagnostics").mockResolvedValue(found);
    pane(row({ state: "Completed" }));
    await vi.advanceTimersByTimeAsync(5000);
    cleanup();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    pane(row({ state: "Running" }));
    await vi.advanceTimersByTimeAsync(5000);
    expect(diagnostics).not.toHaveBeenCalled();
    hidden.mockReturnValue(false);
    await vi.advanceTimersByTimeAsync(2000);
    expect(diagnostics).toHaveBeenCalled();
  });
});

describe("export receipt", () => {
  it("saves the exact bytes under a safe name and drops the address at once", async () => {
    const bytes = new Blob(['{"size_bytes":9007199254740993}'], { type: "application/json" });
    vi.spyOn(api, "receipt").mockResolvedValue(bytes);
    const order: string[] = [];
    const create = vi.fn<(blob: Blob) => string>(() => (order.push("create"), "blob:here"));
    const revoke = vi.fn(() => void order.push("revoke"));
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: create, revokeObjectURL: revoke }));
    const links: { href: string; download: string }[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      order.push("click");
      links.push({ href: this.href, download: this.download });
    });
    const act = pane(row({ state: "Completed", downloaded_bytes: 1024 }));
    expect(screen.getByText("Signed by this installation — detects later changes; does not prove origin to third parties")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Export receipt" }));
    await waitFor(() => expect(order).toEqual(["create", "click", "revoke"]));
    expect(create.mock.calls[0]![0]).toBe(bytes);
    expect(links).toEqual([{ href: "blob:here", download: "setup.exe.downdeck-receipt.json" }]);
    expect(act.mock.calls[0]).toHaveLength(2);
  });

  it("drops the address when the browser refuses the click", () => {
    const revoke = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:x", revokeObjectURL: revoke }));
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {
      throw new Error("refused");
    });
    expect(() => saveFile(new Blob([]), "a")).toThrow("refused");
    expect(revoke).toHaveBeenCalledWith("blob:x");
  });

  it("is offered for completed downloads only", () => {
    pane(row({ state: "Paused" }));
    expect(screen.queryByRole("button", { name: "Export receipt" })).toBeNull();
  });

  it.each([
    ["../../etc/passwd", "_.._etc_passwd"],
    ["a\u202egnp.exe\n", "a_gnp.exe_"],
    ['x<y>:"z|?*\\.zip', "x_y___z____.zip"],
    ["...", "download"],
  ])("makes %j safe", (name, safe) => {
    expect(receiptName(name)).toBe(`${safe}.downdeck-receipt.json`);
  });

  it("asks for the file with the session only and keeps the body as it is", async () => {
    const bytes = new Blob(["{}"]);
    const fetched = vi.fn(async () => ({ ok: true, status: 200, blob: async () => bytes, json: async () => ({}) }) as unknown as Response);
    vi.stubGlobal("fetch", fetched);
    expect(await api.receipt("a/b")).toBe(bytes);
    expect(fetched).toHaveBeenCalledWith("v1/downloads/a%2Fb/receipt", expect.objectContaining({ method: "GET", credentials: "same-origin" }));
    fetched.mockResolvedValueOnce({ ok: false, status: 409, statusText: "", headers: new Headers(), json: async () => ({ error: { code: "CONFLICT", message: "only a completed download has a receipt" } }) } as unknown as Response);
    await expect(api.receipt("1")).rejects.toEqual(new ApiError(409, "CONFLICT", "only a completed download has a receipt"));
  });
});

describe("peers", () => {
  it("have a tab for torrents only, which the arrow keys reach", async () => {
    vi.spyOn(api, "peers").mockResolvedValue({ id: "1", is_torrent: true, peer_count: 3, peers: [], peers_redacted: true, bytes_from_peers: 0, bytes_from_webseeds: 0, webseeds: [] });
    pane(row());
    expect(screen.queryByRole("tab")).toBeNull();
    cleanup();
    pane(row({ category: "torrent" }));
    const overview = screen.getByRole("tab", { name: "Overview" });
    overview.focus();
    await fireEvent.keyDown(overview, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: "Peers" }).getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(screen.getByRole("tab", { name: "Peers" }));
    expect(await screen.findByText(/Peer addresses are only visible to local clients/)).toBeTruthy();
  });
});
