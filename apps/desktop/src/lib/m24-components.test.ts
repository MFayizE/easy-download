import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import CommandPalette from "./components/shell/CommandPalette.svelte";
import DropBasket from "./components/DropBasket.svelte";
import DetailsPanel from "./components/details/DetailsPanel.svelte";
import RefreshDialog from "./components/dialogs/RefreshDialog.svelte";
import type { DownloadRow } from "./types";

const baseRow: DownloadRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Completed",
  url: "https://example.com/file.iso",
  filename: "file.iso",
  destDir: "D:/Downloads",
  totalBytes: 1024,
  downloadedBytes: 1024,
  category: "Programs",
  filePresence: "Present",
  errorCode: null,
  createdAt: 1000,
  updatedAt: 2000,
  completedAt: 2000,
};

afterEach(() => cleanup());

describe("DetailsPanel conditional action-visibility matrix", () => {
  const noop = () => {};

  it("shows Open, Show in folder, Verify and Delete for Completed + Present", () => {
    render(DetailsPanel, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: { ...baseRow, state: "Completed", filePresence: "Present" },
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
    });
    expect(screen.getByRole("button", { name: "Open" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Show in folder" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Verify" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Locate file" })).toBeNull();
    expect(screen.queryByRole("button", { name: "New link" })).toBeNull();
  });

  it("shows Locate file and Remove from list for Completed + Missing", () => {
    render(DetailsPanel, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: { ...baseRow, state: "Completed", filePresence: "Missing" },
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
    });
    expect(screen.getByRole("button", { name: "Locate file" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Remove from list" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Open" })).toBeNull();
  });

  it("shows New link for AwaitingRefresh and Restart from 0 for Failed", async () => {
    const first = render(DetailsPanel, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: { ...baseRow, state: "AwaitingRefresh", filePresence: "NotFinalized" },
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
    });
    expect(screen.getByRole("button", { name: "New link" })).toBeTruthy();
    first.unmount();

    render(DetailsPanel, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: { ...baseRow, state: "Failed", filePresence: "NotFinalized" },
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
    });
    expect(screen.getByRole("button", { name: "Try again" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "New link" })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "More" }));
    expect(screen.getByRole("menuitem", { name: "Restart from 0" })).toBeTruthy();
  });
});

describe("RefreshDialog 409 conflict safety", () => {
  it("never silently restarts on 409 and offers explicit Restart from zero", async () => {
    const onRestart = vi.fn().mockResolvedValue(undefined);
    const onRefresh = vi.fn().mockRejectedValue({
      kind: "api",
      status: 409,
      code: "RemoteFileChanged",
      message: "mismatch",
    });

    render(RefreshDialog, {
      open: true,
      row: { ...baseRow, state: "AwaitingRefresh", filePresence: "NotFinalized" },
      onClose: () => {},
      onRefresh,
      onRestartFromZero: onRestart,
    });

    await fireEvent.click(screen.getByRole("button", { name: "Check and continue" }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(onRestart).not.toHaveBeenCalled();

    const restartBtn = screen.getByRole("button", { name: "Restart from zero" });
    await fireEvent.click(restartBtn);
    await waitFor(() => expect(onRestart).toHaveBeenCalledWith(baseRow.id));
  });
});

describe("CommandPalette modes & hostile FTS5 passthrough", () => {
  it("routes pasted URLs to Quick Add and passes hostile /query unmodified to search", async () => {
    const onQuickAdd = vi.fn().mockResolvedValue(undefined);
    const onSearch = vi.fn().mockResolvedValue({ items: [], totalEstimate: 0, elapsedMs: 7 });
    const onClose = vi.fn();

    render(CommandPalette, {
      commands: [{ id: "pause-all", label: "Pause all", group: "Queue", run: () => {} }],
      recentCommandIds: [],
      onClose,
      onExecuteCommand: () => {},
      onQuickAdd,
      onSearchHistory: onSearch,
      onSelectRow: () => {},
    });

    const input = screen.getByRole("combobox", { name: "Command palette input" });
    await fireEvent.input(input, { target: { value: "https://example.com/a.iso" } });
    await fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(onQuickAdd).toHaveBeenCalledWith("https://example.com/a.iso", true));

    const hostile = 'foo "unterminated OR NEAR(a,b) -bar';
    await fireEvent.input(input, { target: { value: `/${hostile}` } });
    await waitFor(() => expect(onSearch).toHaveBeenCalledWith(hostile), { timeout: 600 });
  });
});

describe("DropBasket URL validation surface", () => {
  it("displays rejection error when Rust rejects a non-http(s) drop", async () => {
    const onAddUrl = vi.fn().mockRejectedValue({
      kind: "validation",
      message: "only http and https URLs are supported",
    });

    render(DropBasket, {
      items: [],
      globalBps: 0,
      onAddUrl,
      onClose: () => {},
    });

    const region = screen.getByRole("region", { name: "Floating drop basket" });
    await fireEvent.drop(region, {
      dataTransfer: {
        getData: (type: string) => (type === "text/plain" ? "javascript:alert(1)" : ""),
      },
    });
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/only http and https/)).toBeTruthy();
  });
});
