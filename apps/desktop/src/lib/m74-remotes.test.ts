import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import HandoffDialog from "./components/HandoffDialog.svelte";
import InspectorDrawer from "./components/InspectorDrawer.svelte";
import RemotesTab from "./components/RemotesTab.svelte";
import { api } from "./ipc";
import type { DownloadDetailView, DownloadRow, HandoffResult, SavedRemote } from "./types";

const remote = (id: string, label: string): SavedRemote => ({
  id,
  label,
  url: `https://${label}.example:8443`,
  pinSha256: null,
  createdAt: 1,
});

const row: DownloadRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Paused",
  url: "https://example.com/file.iso",
  filename: "file.iso",
  destDir: "D:/Downloads",
  totalBytes: 1000,
  downloadedBytes: 370,
  category: "Programs",
  filePresence: "NotFinalized",
  errorCode: null,
  createdAt: 1,
  updatedAt: 2,
  completedAt: null,
};

const result: HandoffResult = {
  handoff: { remoteLabel: "nas", remoteDownloadId: "r-1", handedOffAt: 5 },
  withheldHeaders: [],
};

const button = (name: string | RegExp) => screen.getByRole("button", { name });
const field = (name: RegExp) => screen.getByLabelText<HTMLInputElement>(name);

beforeEach(() => {
  vi.spyOn(api, "listRemotes").mockResolvedValue([remote("a", "nas"), remote("b", "seedbox")]);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("saved remotes", () => {
  it("sends the key once and keeps it in no field, also after a refusal", async () => {
    const save = vi
      .spyOn(api, "addRemote")
      .mockRejectedValueOnce({ message: "use https://" })
      .mockResolvedValueOnce(remote("c", "attic"));
    render(RemotesTab);
    await screen.findByText("seedbox");
    expect(field(/API key/).type).toBe("password");

    await fireEvent.input(field(/Name/), { target: { value: " attic " } });
    await fireEvent.input(field(/Address/), { target: { value: "https://attic.example" } });
    await fireEvent.input(field(/API key/), { target: { value: "SENTINEL" } });
    await fireEvent.click(button("Save remote"));
    expect((await screen.findByRole("alert")).textContent).toBe("use https://");
    expect(field(/API key/).value).toBe("");
    expect(field(/Address/).value).toBe("https://attic.example");

    await fireEvent.input(field(/API key/), { target: { value: "SENTINEL" } });
    await fireEvent.click(button("Save remote"));
    await screen.findByText("Saved attic.");
    expect(save).toHaveBeenLastCalledWith({
      label: "attic",
      url: "https://attic.example",
      apiKey: "SENTINEL",
    });
    expect(document.body.innerHTML).not.toContain("SENTINEL");
  });

  it("removes the chosen remote", async () => {
    const remove = vi.spyOn(api, "deleteRemote").mockResolvedValue();
    render(RemotesTab);
    await fireEvent.click(await screen.findByRole("button", { name: "Remove seedbox" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith("b"));
  });
});

describe("hand-off", () => {
  const open = (headerNames: string[]) => {
    vi.spyOn(api, "getDownloadDetail").mockResolvedValue({
      requestHeaderNames: headerNames,
    } as DownloadDetailView);
    const props = {
      rows: [row],
      onClose: vi.fn(),
      onDone: vi.fn(),
      onManageRemotes: vi.fn(),
    };
    return { props, ...render(HandoffDialog, props) };
  };

  it("names the headers and the destination, and sends them only after consent", async () => {
    const send = vi.spyOn(api, "handoffDownload").mockResolvedValue(result);
    const { props, unmount } = open(["Cookie", "Referer"]);
    const consent = await screen.findByRole<HTMLInputElement>("checkbox");
    expect(consent.checked).toBe(false);
    expect(screen.getByText("Cookie, Referer")).toBeTruthy();
    expect(screen.getByText("https://nas.example:8443")).toBeTruthy();

    await fireEvent.click(button("Send"));
    expect(send).toHaveBeenLastCalledWith({ id: row.id, remoteId: "a", sendHeaders: false });
    await waitFor(() => expect(props.onDone).toHaveBeenCalledWith([result]));

    await fireEvent.click(consent);
    await fireEvent.click(button("Send"));
    expect(send).toHaveBeenLastCalledWith({ id: row.id, remoteId: "a", sendHeaders: true });

    // Another destination and another opening both ask again.
    const choice = screen.getByRole("combobox");
    await fireEvent.change(choice, { target: { value: "b" } });
    expect(consent.checked).toBe(false);
    await fireEvent.click(consent);
    unmount();
    open(["Cookie"]);
    expect((await screen.findByRole<HTMLInputElement>("checkbox")).checked).toBe(false);
  });

  it("shows a refusal, and asks nothing when there are no headers", async () => {
    vi.spyOn(api, "handoffDownload").mockRejectedValue({ message: "The remote is too old." });
    const { props } = open([]);
    await screen.findByRole("combobox");
    expect(screen.queryByRole("checkbox")).toBeNull();
    await fireEvent.click(button("Send"));
    expect((await screen.findByRole("alert")).textContent).toBe("The remote is too old.");
    expect(props.onDone).not.toHaveBeenCalled();
  });

  it("leads to the settings when no remote is saved", async () => {
    vi.spyOn(api, "listRemotes").mockResolvedValue([]);
    const { props } = open([]);
    await fireEvent.click(await screen.findByRole("button", { name: "Add a remote…" }));
    expect(props.onManageRemotes).toHaveBeenCalled();
  });

  it("is offered for unfinished web downloads only", async () => {
    const noop = () => {};
    const onOpenHandoff = vi.fn();
    const props = {
      open: true,
      dock: "bottom" as const,
      heightPx: 260,
      row,
      detail: null,
      liveSegments: null,
      logs: [],
      onClose: noop,
      onHeightChange: noop,
      onDockToggle: noop,
      onPause: noop,
      onResume: noop,
      onRestartFromZero: noop,
      onCancel: noop,
      onOpenFile: noop,
      onRevealInFolder: noop,
      onVerify: async () => null,
      onOpenRefresh: noop,
      onOpenRelink: noop,
      onDelete: noop,
      onCopy: noop,
      onOpenHandoff,
    };
    const { rerender } = render(InspectorDrawer, props);
    await fireEvent.click(button("Send to another computer…"));
    expect(onOpenHandoff).toHaveBeenCalledWith(row);
    for (const other of [
      { ...row, state: "Completed" as const },
      { ...row, url: "sftp://example.com/file" },
    ]) {
      await rerender({ ...props, row: other });
      expect(screen.queryByRole("button", { name: "Send to another computer…" })).toBeNull();
    }
  });
});
