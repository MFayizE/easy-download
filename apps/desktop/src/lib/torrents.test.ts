/** What the application shows of a torrent, and how much of it goes to others. */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockActions, noWork } from "./__fixtures__/details";
import AddUrlDialog from "./components/dialogs/AddUrlDialog.svelte";
import ChangeDialog from "./components/dialogs/ChangeDialog.svelte";
import StatusCell from "./components/list/StatusCell.svelte";
import { commandsFor } from "./rowActions";
import { isShared, ratioOf, shareNote, torrentWork, UNTIL_STOPPED } from "./torrents";
import type { DownloadRow, TorrentView } from "./types";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));
const sent = (command: string) =>
  invokeMock.mock.calls.filter(([name]) => name === command).map(([, payload]) => payload?.args);

const MIB = 1_048_576;
const row = (torrent: Partial<TorrentView>, over: Partial<DownloadRow> = {}): DownloadRow => ({
  id: "t",
  state: "Running",
  url: "https://torrent.local/0123",
  filename: "film",
  destDir: "D:/Downloads",
  totalBytes: 100 * MIB,
  downloadedBytes: 0,
  category: "torrent",
  filePresence: "NotFinalized",
  errorCode: null,
  createdAt: 1,
  updatedAt: 1,
  completedAt: null,
  torrent: { activity: "downloading", uploadedBytes: 0, shareGoalBytes: 0, ...torrent },
  ...over,
});
const complete = { state: "Completed", filePresence: "Present" } as const;
const sharing = { activity: "sharing", uploadedBytes: MIB, shareGoalBytes: 200 * MIB } as const;

beforeEach(() => {
  invokeMock.mockImplementation(async (name: string) => {
    if (name === "get_recent_folders") return [];
    if (name === "enqueue_torrent") return { id: "new", state: "Queued", duplicateOf: null };
    return undefined;
  });
});
afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

describe("what a torrent does", () => {
  it("is told only while it does it", () => {
    expect(torrentWork(row({ activity: "fetching_details" }))).toBe("Fetching details");
    expect(torrentWork(row({ activity: "looking_for_peers" }))).toBe("Looking for peers");
    expect(torrentWork(row({}))).toBeUndefined();
    // The state is newer than the rest of the row.
    expect(torrentWork(row({ activity: "looking_for_peers" }, { state: "Paused" }))).toBeUndefined();
    expect(torrentWork(row(sharing, complete))).toBe("Sharing");
    expect(torrentWork({ state: "Running", totalBytes: null })).toBeUndefined();
  });

  it("stands in the list where the size is not known yet", () => {
    render(StatusCell, { row: row({ activity: "fetching_details" }, { totalBytes: null }) });
    expect(screen.getByText("Fetching details")).toBeTruthy();
  });

  it("names what others got", () => {
    expect(shareNote(row({}))).toBe("Nothing");
    expect(shareNote(row(sharing))).toBe("1.0 MiB of 200.0 MiB");
    expect(shareNote(row({ ...sharing, shareGoalBytes: 0 }))).toBe("1.0 MiB");
    const always = row({ ...sharing, shareGoalBytes: 100 * MIB * UNTIL_STOPPED });
    expect(shareNote(always)).toBe("1.0 MiB, until you stop it");
    expect(ratioOf(row(sharing))).toBe(2);
    expect(ratioOf(row(sharing, { totalBytes: null }))).toBe(0);
    expect(isShared(row({ ...sharing, uploadedBytes: 200 * MIB }))).toBe(false);
  });
});

describe("sharing", () => {
  const labels = (...rows: DownloadRow[]) =>
    commandsFor(rows, rows.map((r) => r.id), mockActions(), noWork()).map((c) => c.label);

  it("is offered for torrents, and can be stopped", () => {
    expect(labels(row({}))).toContain("Share with others…");
    expect(labels(row({}))).not.toContain("Stop sharing");
    expect(labels(row(sharing, complete))).toContain("Stop sharing");
    expect(labels(row({}, { state: "Cancelled" })).join()).not.toMatch(/Share/);
    expect(labels(row({}, { url: "https://example.com/a", category: "Video" })).join()).not.toMatch(
      /Share/,
    );
  });

  it("starts from what was chosen before", async () => {
    const onClose = vi.fn();
    render(ChangeDialog, {
      rows: [row({ shareGoalBytes: 150 * MIB }, complete)],
      share: true,
      onSaved: vi.fn(),
      onClose,
    });
    const choice = screen.getByLabelText("Share with others");
    expect(screen.getByRole("option", { name: "1.5 times its size", selected: true })).toBeTruthy();
    await fireEvent.change(choice, { target: { value: "1" } });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(sent("resume_download")).toEqual([{ id: "t", seedRatio: 1 }]);
  });

  it("is a choice for a magnet link, with nothing as the start", async () => {
    render(AddUrlDialog, {
      initialText: "magnet:?xt=urn:btih:0123",
      onClose: vi.fn(),
      onAdded: vi.fn(),
    });
    const choice = await screen.findByLabelText("Share with others");
    expect(screen.getByRole("option", { name: "Nothing", selected: true })).toBeTruthy();
    await fireEvent.change(choice, { target: { value: String(UNTIL_STOPPED) } });
    await fireEvent.click(screen.getByRole("button", { name: "Add download" }));
    await waitFor(() =>
      expect(sent("enqueue_torrent")).toEqual([
        { magnetOrTorrentB64: "magnet:?xt=urn:btih:0123", seedRatio: UNTIL_STOPPED },
      ]),
    );
  });
});
