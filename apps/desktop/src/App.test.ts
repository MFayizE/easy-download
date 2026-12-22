import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App.svelte";

const invokeMock = vi.fn();
const listenMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: unknown[]) => listenMock(...args),
}));

const sampleRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Running",
  url: "https://releases.ubuntu.com/ubuntu-24.04.iso",
  filename: "ubuntu-24.04.iso",
  destDir: "D:/Downloads",
  totalBytes: 1_000_000,
  downloadedBytes: 500_000,
  category: "Programs",
  filePresence: "NotFinalized",
  errorCode: null,
  createdAt: 1_797_619_200_000,
  updatedAt: 1_797_619_205_000,
  completedAt: null,
};

describe("App shell (M2.3)", () => {
  const origGetRect = Element.prototype.getBoundingClientRect;
  const origClientHeight = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientHeight");
  const origClientWidth = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientWidth");
  const origResizeObserver = globalThis.ResizeObserver;

  beforeEach(() => {
    Object.defineProperty(HTMLElement.prototype, "clientHeight", {
      configurable: true,
      get: () => 600,
    });
    Object.defineProperty(HTMLElement.prototype, "clientWidth", {
      configurable: true,
      get: () => 1000,
    });
    Element.prototype.getBoundingClientRect = () =>
      ({
        width: 1000,
        height: 600,
        top: 0,
        left: 0,
        right: 1000,
        bottom: 600,
        x: 0,
        y: 0,
        toJSON: () => ({}),
      }) as DOMRect;
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    } as unknown as typeof ResizeObserver;
    invokeMock.mockReset();
    listenMock.mockReset();
    listenMock.mockResolvedValue(() => {});
    invokeMock.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case "get_connection_state":
          return { state: "connected", daemonVersion: "0.1.0", portable: true };
        case "get_portable_status":
          return {
            portable: true,
            dataDir: "D:/portable/data",
            daemonPortable: true,
            modeMismatch: false,
            platform: "windows",
            webviewCacheCaveat: false,
            caveat: null,
          };
        case "get_ui_preferences":
          return {
            theme: "system",
            density: "default",
            sidebarCollapsed: false,
            sidebarWidth: 224,
            columns: [],
            sort: { field: "createdAt", dir: "desc" },
            silentMode: false,
          };
        case "take_pending_urls":
          return [];
        case "get_stats":
          return {
            countsByState: { Running: 1, Completed: 49999 },
            countsByCategory: { Programs: 50000 },
            globalBps: 50_000_000,
            active: 1,
            queued: 0,
          };
        case "list_downloads":
          return { items: [sampleRow], nextCursor: null };
        case "update_ui_preferences":
          return null;
        case "delete_download":
          return null;
        default:
          return null;
      }
    });
  });

  afterEach(() => {
    if (origClientHeight) {
      Object.defineProperty(HTMLElement.prototype, "clientHeight", origClientHeight);
    }
    if (origClientWidth) {
      Object.defineProperty(HTMLElement.prototype, "clientWidth", origClientWidth);
    }
    Element.prototype.getBoundingClientRect = origGetRect;
    globalThis.ResizeObserver = origResizeObserver;
    cleanup();
  });

  it("renders semantic landmarks, daemon counts, Portable badge, and ARIA grid", async () => {
    render(App);
    const grid = await screen.findByRole("grid", { name: "Downloads" });
    await waitFor(() => {
      expect(grid.getAttribute("aria-rowcount")).toBe("50000");
    });
    expect(screen.getByRole("navigation")).toBeTruthy();
    expect(screen.getByRole("banner")).toBeTruthy();
    expect(screen.getByRole("contentinfo")).toBeTruthy();
    expect(screen.getAllByText("Portable").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("Connected")).toBeTruthy();
    expect(await screen.findByText("ubuntu-24.04.iso")).toBeTruthy();
  });

  it("shows Undo toast on Delete without deleting immediately, and confirm dialog on Shift+Delete", async () => {
    render(App);
    await screen.findByText("ubuntu-24.04.iso");
    const grid = screen.getByRole("grid", { name: "Downloads" });
    grid.focus();

    await fireEvent.keyDown(grid, { key: "ArrowDown" });
    await fireEvent.keyDown(grid, { key: "Delete" });
    expect(await screen.findByText("Removed 1 item from list")).toBeTruthy();
    expect(invokeMock).not.toHaveBeenCalledWith("delete_download", expect.anything());

    await fireEvent.click(screen.getByRole("button", { name: "Undo" }));
    expect(await screen.findByText("ubuntu-24.04.iso")).toBeTruthy();

    grid.focus();
    await fireEvent.keyDown(grid, { key: "ArrowDown" });
    await fireEvent.keyDown(grid, { key: "Delete", shiftKey: true });
    expect(await screen.findByRole("alertdialog")).toBeTruthy();
    expect(screen.getByText("Delete 1 file from disk?")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("delete_download", {
        args: { id: sampleRow.id, deleteFile: true },
      });
    });
  });

  it("shows Finalizing with a percentage while a stream is assembled (M7.1)", async () => {
    const handlers = new Map<string, (event: { payload: unknown }) => void>();
    listenMock.mockImplementation(async (name: string, handler: (e: { payload: unknown }) => void) => {
      handlers.set(name, handler);
      return () => {};
    });
    render(App);
    await screen.findByText("ubuntu-24.04.iso");
    await waitFor(() => expect(handlers.has("progress")).toBe(true));

    handlers.get("download-event")?.({
      payload: {
        type: "state_changed",
        id: sampleRow.id,
        from: "Running",
        to: "Finalizing",
        tsMs: 1,
      },
    });
    handlers.get("progress")?.({
      payload: {
        seq: 1,
        tsMs: 2,
        globalBps: 0,
        items: [
          {
            id: sampleRow.id,
            downloadedBytes: 370_000,
            totalBytes: 1_000_000,
            speedBps: 0,
            etaSecs: null,
            activeWorkers: 1,
            protocol: "unknown",
          },
        ],
      },
    });

    // Both are plain grid-cell text, so a screen reader reads them with the row.
    expect(await screen.findByText("37%")).toBeTruthy();
    const row = screen.getByText("ubuntu-24.04.iso").closest('[role="row"]');
    expect(row?.textContent).toContain("Finalizing");
  });

  it("shows Disconnected banner with Retry when daemon is unavailable", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_connection_state") {
        return { state: "disconnected", reason: "The download daemon is not reachable." };
      }
      if (cmd === "get_portable_status") {
        return {
          portable: false,
          dataDir: null,
          daemonPortable: null,
          modeMismatch: false,
          platform: "windows",
          webviewCacheCaveat: false,
          caveat: null,
        };
      }
      if (cmd === "get_ui_preferences") {
        return {
          theme: "system",
          density: "default",
          sidebarCollapsed: false,
          sidebarWidth: 224,
          columns: [],
          sort: { field: "createdAt", dir: "desc" },
          silentMode: false,
        };
      }
      if (cmd === "take_pending_urls") return [];
      return null;
    });

    render(App);
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/Daemon disconnected/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });
});
