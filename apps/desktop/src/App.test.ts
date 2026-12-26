import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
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
        case "get_start_with_computer":
          return { available: true, on: false };
        case "set_start_with_computer":
          return { available: true, on: true };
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
        case "get_settings":
          return {
            defaultDestDir: "D:/Downloads",
            overflowDir: null,
            maxConcurrentDownloads: 4,
            defaultMaxConnsPerDownload: 8,
            writeBufferMb: 16,
            globalMaxBps: null,
            http3Mode: "auto",
            overwriteExisting: false,
            sqliteSynchronousFull: false,
            pauseOnMetered: true,
            keepAwake: true,
          };
        case "list_rules":
        case "list_sidecars":
        case "native_host_status":
          return [];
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
    // Only a lost connection is worth a place on the screen.
    expect(screen.queryByText(/connect/i)).toBeNull();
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
    expect(screen.getByText("Delete the file?")).toBeTruthy();

    const confirm = (name: string) =>
      fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name }));
    const base = invokeMock.getMockImplementation();
    invokeMock.mockImplementation(async (cmd: string, payload?: { args: { trash?: boolean } }) => {
      if (cmd === "delete_download" && payload?.args.trash) {
        throw { kind: "api", status: 422, code: "CONFLICT", message: "no recycle bin" };
      }
      return base?.(cmd, payload);
    });
    await confirm("Delete");
    // Without a recycle bin nothing is deleted before a second question.
    expect(await screen.findByText("Delete the file for good?")).toBeTruthy();
    const deleted = () =>
      invokeMock.mock.calls.filter(([cmd]) => cmd === "delete_download").map(([, payload]) => payload);
    expect(deleted()).toEqual([{ args: { id: sampleRow.id, trash: true } }]);
    await confirm("Delete for good");
    await waitFor(() =>
      expect(deleted()[1]).toEqual({ args: { id: sampleRow.id, deleteFile: true } }),
    );
    expect(screen.queryByRole("alertdialog")).toBeNull();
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
    expect(row?.textContent).toContain("Finishing");
  });

  describe("metered connections (M7.3)", () => {
    /** `overrides` answers a command instead of the shared mock. */
    function answer(overrides: Record<string, unknown>) {
      const base = invokeMock.getMockImplementation();
      invokeMock.mockImplementation(async (cmd: string, ...rest: unknown[]) =>
        cmd in overrides ? overrides[cmd] : base?.(cmd, ...rest),
      );
    }
    const stats = {
      countsByState: { Running: 1 },
      countsByCategory: { Programs: 1 },
      globalBps: 0,
      active: 1,
      queued: 0,
      meteredStatus: "metered",
    };
    const prefs = {
      theme: "system",
      density: "default",
      sidebarCollapsed: false,
      sidebarWidth: 224,
      columns: [],
      sort: { field: "createdAt", dir: "desc" },
      silentMode: false,
    };
    const offer = /This connection is metered/;

    it("offers the setting once, remembers that, and turns it on when accepted", async () => {
      answer({ get_stats: stats, get_settings: { pauseOnMetered: false } });
      render(App);
      await screen.findByText(offer);
      expect(within(screen.getByRole("contentinfo")).getByText("Metered")).toBeTruthy();
      expect(invokeMock).toHaveBeenCalledWith("update_ui_preferences", {
        patch: { meteredOfferSeen: true },
      });
      await fireEvent.click(screen.getByRole("button", { name: "Pause on metered" }));
      expect(invokeMock).toHaveBeenCalledWith("update_settings", { patch: { pauseOnMetered: true } });
      expect(screen.queryByText(offer)).toBeNull();
    });

    it("changes nothing when declined", async () => {
      answer({ get_stats: stats, get_settings: { pauseOnMetered: false } });
      render(App);
      await screen.findByText(offer);
      await fireEvent.click(screen.getByRole("button", { name: "No, thanks" }));
      expect(screen.queryByText(offer)).toBeNull();
      expect(invokeMock).not.toHaveBeenCalledWith("update_settings", expect.anything());
    });

    it.each([
      ["it was offered before", { get_ui_preferences: { ...prefs, meteredOfferSeen: true } }],
      ["the setting is on", { get_settings: { pauseOnMetered: true } }],
      ["nothing downloads", { get_stats: { ...stats, active: 0 } }],
      ["the status is unknown", { get_stats: { ...stats, meteredStatus: "unknown" } }],
    ])("makes no offer when %s", async (_, overrides) => {
      answer({ get_stats: stats, get_settings: { pauseOnMetered: false }, ...overrides });
      render(App);
      await screen.findByText("ubuntu-24.04.iso");
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(screen.queryByText(offer)).toBeNull();
    });

    it("tells an automatic pause from a manual one in the list", async () => {
      const handlers = new Map<string, (event: { payload: unknown }) => void>();
      listenMock.mockImplementation(async (name: string, handler: (e: { payload: unknown }) => void) => {
        handlers.set(name, handler);
        return () => {};
      });
      let pauseReason: string | null = "metered";
      const base = invokeMock.getMockImplementation();
      invokeMock.mockImplementation(async (cmd: string) =>
        cmd === "get_download_detail"
          ? { summary: { ...sampleRow, state: "Paused", pauseReason } }
          : base?.(cmd),
      );
      render(App);
      const row = (await screen.findByText("ubuntu-24.04.iso")).closest('[role="row"]')!;
      await waitFor(() => expect(handlers.has("download-event")).toBe(true));
      const change = (from: string, to: string) =>
        handlers.get("download-event")?.({
          payload: { type: "state_changed", id: sampleRow.id, from, to, tsMs: 1 },
        });

      change("Running", "Paused");
      await waitFor(() => expect(row.textContent).toContain("Metered pause"));
      await fireEvent.contextMenu(row);
      expect(await screen.findByRole("menuitem", { name: "Resume anyway" })).toBeTruthy();

      change("Paused", "Running");
      await waitFor(() => expect(row.textContent).toContain("Downloading"));
      pauseReason = null;
      change("Running", "Paused");
      await waitFor(() => expect(row.textContent).toContain("Paused"));
      expect(row.textContent).not.toContain("Metered");
    });
  });

  describe("shell (M8.2)", () => {
    const empty = {
      get_stats: { countsByState: {}, countsByCategory: {}, globalBps: 0, active: 0, queued: 0 },
      list_downloads: { items: [], nextCursor: null },
    };

    function answer(overrides: Record<string, unknown>) {
      const base = invokeMock.getMockImplementation();
      invokeMock.mockImplementation(async (cmd: string, ...rest: unknown[]) =>
        cmd in overrides ? overrides[cmd] : base?.(cmd, ...rest),
      );
    }

    it("shows the first steps on an empty deck until they are dismissed", async () => {
      answer({
        ...empty,
        pick_directory: { path: "D:/Files" },
        update_settings: { defaultDestDir: "D:/Files" },
      });
      render(App);
      const card = await screen.findByRole("region", { name: "First steps" });
      expect(screen.queryByRole("grid")).toBeNull();

      await fireEvent.click(within(card).getByRole("button", { name: /Choose the default folder/ }));
      await screen.findByText("New downloads go to D:/Files");
      expect(invokeMock).toHaveBeenCalledWith("update_settings", {
        patch: { defaultDestDir: "D:/Files" },
      });

      await fireEvent.click(within(card).getByRole("button", { name: "Dismiss first steps" }));
      expect(screen.queryByRole("region", { name: "First steps" })).toBeNull();
      expect(invokeMock).toHaveBeenCalledWith("update_ui_preferences", {
        patch: { firstRunDismissed: true },
      });
      expect(screen.getByRole("button", { name: "Add download" })).toBeTruthy();
    });

    const browser = (over = {}) => ({
      browser: "edge",
      state: "absent",
      detail: "",
      onThisComputer: true,
      extension: "manual",
      lastContactMs: null,
      sharedWith: [],
      ...over,
    });

    it("keeps asking for a browser above the list, until one works", async () => {
      answer({ native_host_status: [browser()] });
      render(App);
      const strip = await screen.findByRole("region", { name: "First steps" });
      expect(within(strip).getByRole("button", { name: "Connect browser" })).toBeTruthy();

      answer({ native_host_status: [browser({ state: "installed" })] });
      window.dispatchEvent(new Event("focus"));
      await within(strip).findByText(/Add the Downdeck extension in Edge/);

      answer({ native_host_status: [browser({ state: "installed", lastContactMs: Date.now() })] });
      window.dispatchEvent(new Event("focus"));
      await waitFor(() => expect(screen.queryByRole("region", { name: "First steps" })).toBeNull());
    });

    it("notices a working browser without a new focus", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        answer({ native_host_status: [browser({ state: "installed" })] });
        render(App);
        await screen.findByRole("region", { name: "First steps" });
        answer({ native_host_status: [browser({ state: "installed", lastContactMs: Date.now() })] });
        await vi.advanceTimersByTimeAsync(15_000);
        await waitFor(() => expect(screen.queryByRole("region", { name: "First steps" })).toBeNull());
      } finally {
        vi.useRealTimers();
      }
    });

    it("names only browsers of this computer, one of which is enough", async () => {
      const waiting = { state: "installed" };
      answer({
        native_host_status: [
          browser({ ...waiting, browser: "chrome" }),
          browser(waiting),
          browser({ ...waiting, browser: "firefox", onThisComputer: false }),
        ],
      });
      render(App);
      const strip = await screen.findByRole("region", { name: "First steps" });
      expect(strip.textContent).toContain("extension in Chrome or Edge.");
    });

    it("does not ask for what is not possible yet", async () => {
      answer({ native_host_status: [browser({ extension: "none" })] });
      render(App);
      await screen.findByRole("grid");
      await waitFor(() => expect(invokeMock).toHaveBeenCalledWith("native_host_status", { args: null }));
      expect(screen.queryByRole("region", { name: "First steps" })).toBeNull();
    });

    it("counts in the bottom bar which browsers of this computer are connected", async () => {
      answer({
        native_host_status: [
          browser({ state: "installed", lastContactMs: Date.now() }),
          browser({ browser: "chrome", state: "installed" }),
          browser({ browser: "firefox", onThisComputer: false }),
        ],
      });
      render(App);
      const button = await screen.findByRole("button", {
        name: "Browsers. Connected: Edge. Not connected: Chrome. Open the settings",
      });
      expect(button.textContent?.replace(/\s+/g, " ").trim()).toBe("Browsers 1 1");
      await fireEvent.click(button);
      expect(await screen.findByRole("heading", { name: "Browser extension" })).toBeTruthy();
    });

    const helper = (name: string, over = {}) => ({
      name,
      installed: false,
      managed_install: true,
      below_minimum: false,
      license_disclosure: "",
      ...over,
    });
    const preferences = async (over = {}) => ({
      ...(await invokeMock.getMockImplementation()?.("get_ui_preferences")),
      ...over,
    });

    it("shows once what can be set up, and what works gets green", async () => {
      const list = [helper("yt-dlp"), helper("deno"), helper("ffmpeg")];
      const rows = [browser({ state: "installed" }), browser({ browser: "chrome" })];
      const stored = await preferences({ welcomeSeen: false });
      answer({ list_sidecars: list, get_ui_preferences: stored, native_host_status: rows });
      render(App);
      const start = await screen.findByRole("dialog", { name: "Welcome to Downdeck" });
      await within(start).findByText("0 of 2 connected");
      await within(start).findByText("0 of 3 ready");
      expect(within(start).getByRole("button", { name: "Accept and download, about 153 MB" })).toBeTruthy();

      rows[0] = browser({ state: "installed", lastContactMs: Date.now() });
      answer({ native_host_status: [...rows] });
      await fireEvent.click(within(start).getByRole("button", { name: "Check again" }));
      await within(start).findByText("1 of 2 connected");
      expect(start.querySelectorAll(".state.ok")).toHaveLength(1);

      const autostart = within(start).getByRole<HTMLInputElement>("checkbox", { name: "Start with the computer" });
      expect(autostart.checked).toBe(false);
      await fireEvent.click(autostart);
      expect(invokeMock).toHaveBeenCalledWith("set_start_with_computer", { args: { enabled: true } });
      await waitFor(() => expect(autostart.checked).toBe(true));

      await fireEvent.click(within(start).getByRole("button", { name: "Start using Downdeck" }));
      expect(screen.queryByRole("dialog")).toBeNull();
      expect(invokeMock).toHaveBeenCalledWith("update_ui_preferences", {
        patch: { welcomeSeen: true },
      });
      expect(invokeMock).not.toHaveBeenCalledWith("install_sidecar", expect.anything());

      const bar = screen.getByRole("button", { name: /^Helpers/ });
      expect(bar.title).toBe("Not ready: yt-dlp, Deno and FFmpeg.");
      await fireEvent.click(bar);
      expect(await screen.findByRole("heading", { name: "Video sites and helpers" })).toBeTruthy();
    });

    it("loads what was ticked in the installer, and shows how far it is", async () => {
      let list = [helper("yt-dlp", { installed: true }), helper("deno", { installed: true }), helper("ffmpeg")];
      let finish = () => {};
      const base = invokeMock.getMockImplementation();
      const stored = await preferences({ helpersWanted: ["ffmpeg"] });
      invokeMock.mockImplementation((cmd: string, ...rest: unknown[]) => {
        if (cmd === "list_sidecars") return Promise.resolve(list);
        if (cmd === "get_ui_preferences") return Promise.resolve(stored);
        if (cmd !== "install_sidecar") return base?.(cmd, ...rest);
        list = [...list.slice(0, 2), helper("ffmpeg", { installing: { done_bytes: 45, total_bytes: 100 } })];
        return new Promise((resolve) => (finish = () => resolve(null)));
      });
      render(App);
      const button = await screen.findByRole("button", { name: /Getting FFmpeg\s+45%/ }, { timeout: 3000 });
      expect(button).toBeTruthy();
      expect(screen.queryByRole("dialog")).toBeNull();
      list = [...list.slice(0, 2), helper("ffmpeg", { installed: true })];
      finish();
      expect(await screen.findByText("Installed and verified FFmpeg.")).toBeTruthy();
      expect(screen.getByRole("button", { name: /^Helpers/ }).title).toBe("Ready: yt-dlp, Deno and FFmpeg.");
    });

    it("does not show the first steps again", async () => {
      const base = await invokeMock.getMockImplementation()?.("get_ui_preferences");
      answer({ ...empty, get_ui_preferences: { ...base, firstRunDismissed: true } });
      render(App);
      await screen.findByText("Your deck is empty");
      expect(screen.queryByRole("region", { name: "First steps" })).toBeNull();
    });

    it.each([{ key: "F1" }, { key: "?", shiftKey: true }])(
      "opens the shortcut sheet with %o and gives the focus back",
      async (press) => {
        render(App);
        await screen.findByText("ubuntu-24.04.iso");
        const search = screen.getByLabelText("Search downloads, or paste a link");
        const grid = screen.getByRole("grid");
        await fireEvent.keyDown(search, { key: "?", shiftKey: true });
        expect(screen.queryByRole("dialog")).toBeNull();

        grid.focus();
        await fireEvent.keyDown(grid, press);
        const sheet = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
        expect(sheet.contains(document.activeElement)).toBe(true);
        // The rest of the window does not react meanwhile.
        await fireEvent.keyDown(sheet, { key: "n", ctrlKey: true });
        expect(screen.getAllByRole("dialog")).toHaveLength(1);

        await fireEvent.keyDown(sheet, { key: "Escape" });
        expect(screen.queryByRole("dialog")).toBeNull();
        expect(document.activeElement).toBe(grid);
      },
    );

    it("puts all messages into one column", async () => {
      const handlers = new Map<string, (event: { payload: unknown }) => void>();
      listenMock.mockImplementation(async (name: string, handler: (e: { payload: unknown }) => void) => {
        handlers.set(name, handler);
        return () => {};
      });
      const stats = await invokeMock.getMockImplementation()?.("get_stats");
      answer({
        get_stats: { ...stats, meteredStatus: "metered" },
        get_settings: { pauseOnMetered: false },
      });
      render(App);
      await screen.findByText(/This connection is metered/);
      await waitFor(() => expect(handlers.has("clipboard-url")).toBe(true));
      handlers.get("clipboard-url")?.({ payload: { url: "https://example.com/a.zip" } });
      const grid = screen.getByRole("grid");
      await fireEvent.keyDown(grid, { key: "ArrowDown" });
      await fireEvent.keyDown(grid, { key: "Delete" });

      const undo = await screen.findByRole("button", { name: "Undo" });
      const column = undo.closest('[role="status"]')!;
      expect(column.textContent).toContain("https://example.com/a.zip");
      expect(column.textContent).toContain("This connection is metered");

      await fireEvent.click(within(column as HTMLElement).getByRole("button", { name: "Add" }));
      expect(await screen.findByDisplayValue("https://example.com/a.zip")).toBeTruthy();
    });
  });

  describe("list actions (M8.2)", () => {
    const rows = [
      { ...sampleRow, id: "a", filename: "film.mkv", state: "Paused" },
      { ...sampleRow, id: "b", filename: "song.flac", state: "Running" },
      {
        ...sampleRow,
        id: "c",
        filename: "book.pdf",
        state: "Completed",
        filePresence: "Present",
        url: "https://example.com/book.pdf",
      },
      { ...sampleRow, id: "d", filename: "distro", state: "Running", category: "torrent" },
      { ...sampleRow, id: "e", filename: "gone.zip", state: "Completed", filePresence: "Missing" },
      {
        ...sampleRow,
        id: "f",
        filename: "broken.deb",
        state: "Failed",
        errorMessage: "The server does not answer. Details: connect timeout",
      },
    ];
    const sent = (cmd: string) =>
      invokeMock.mock.calls.filter(([name]) => name === cmd).map(([, payload]) => payload.args.id);
    const rowOf = (name: string) => screen.getByText(name).closest<HTMLElement>('[role="row"]')!;

    beforeEach(async () => {
      const base = invokeMock.getMockImplementation();
      invokeMock.mockImplementation(async (cmd: string, ...rest: unknown[]) => {
        if (cmd === "list_downloads") return { items: rows, nextCursor: null };
        if (cmd === "get_stats") {
          return {
            countsByState: { Running: 2, Paused: 1, Completed: 1 },
            countsByCategory: { Programs: 3, torrent: 1 },
            globalBps: 0,
            active: 2,
            queued: 0,
          };
        }
        return base?.(cmd, ...rest);
      });
      render(App);
      await screen.findByText("film.mkv");
    });

    it("acts on every selected row from the menu", async () => {
      await fireEvent.click(rowOf("film.mkv"));
      await fireEvent.click(rowOf("song.flac"), { ctrlKey: true });
      await fireEvent.click(rowOf("book.pdf"), { ctrlKey: true });
      await fireEvent.contextMenu(rowOf("song.flac"));
      const menu = screen.getByRole("menu", { name: "Actions for 3 downloads" });
      expect(menu.contains(document.activeElement)).toBe(true);
      const names = within(menu)
        .getAllByRole("menuitem")
        .map((item) => item.textContent?.trim());
      expect(names).toEqual([
        "Open 1",
        "Show in folder",
        "Resume 1",
        "Pause 1",
        "Download 1 first",
        "Limit speed 2…",
        "Send 2 to another computer…",
        "Copy 3 URLs",
        "Cancel 2",
        "Remove from list",
        "Delete 3 files…",
      ]);
      await fireEvent.click(within(menu).getByRole("menuitem", { name: "Cancel 2" }));
      await waitFor(() => expect(sent("cancel_download")).toEqual(["a", "b"]));
      expect(screen.queryByRole("menu")).toBeNull();
    });

    it("keeps open details beside a list that no longer has their download, until it is removed", async () => {
      const base = invokeMock.getMockImplementation();
      let items = rows;
      invokeMock.mockImplementation(async (cmd: string, ...rest: unknown[]) => {
        if (cmd === "list_downloads") return { items, nextCursor: null };
        if (cmd === "get_download_detail") return { summary: rows[0], segments: [], tags: [] };
        return base?.(cmd, ...rest);
      });
      const name = rows[0]!.filename;
      const main = screen.getByRole("main");
      const details = () => screen.queryByRole("complementary", { name: "Download details" });
      await fireEvent.click(rowOf(name));
      await fireEvent.click(screen.getByRole("button", { name: "Details" }));
      await waitFor(() => expect(details()).toBeTruthy());

      await fireEvent.click(screen.getByRole("button", { name: "Clear the selection" }));
      items = [];
      await fireEvent.change(screen.getByRole("combobox", { name: "Size" }), { target: { value: "1073741824" } });
      await screen.findByText("No downloads match these filters.");
      expect(details()?.textContent).toContain(name);
      expect(main.className).toContain("dock-right");

      items = rows;
      await fireEvent.change(screen.getByRole("combobox", { name: "Size" }), { target: { value: "0" } });
      const row = await within(screen.getByRole("grid")).findByText(name);
      await fireEvent.click(row.closest('[role="row"]')!);
      await fireEvent.keyDown(screen.getByRole("grid"), { key: "Delete" });
      await waitFor(() => expect(details()).toBeNull());
      expect(main.className).not.toContain("dock-right");
    });

    it("keeps the keyboard on the list when the clicked row is scrolled away", async () => {
      const grid = screen.getByRole("grid");
      const row = rowOf("film.mkv");
      row.focus();
      await fireEvent.click(row);
      expect(document.activeElement).toBe(grid);
      row.focus();
      await fireEvent.keyDown(row, { key: "End" });
      expect(document.activeElement).toBe(grid);
    });

    it("opens the menu with the keyboard and moves in it", async () => {
      const grid = screen.getByRole("grid");
      grid.focus();
      await fireEvent.keyDown(grid, { key: "Home" });
      await fireEvent.keyDown(grid, { key: "F10", shiftKey: true });
      const menu = await screen.findByRole("menu", { name: "Actions" });
      expect(document.activeElement?.textContent?.trim()).toBe("Resume");
      await fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
      expect(document.activeElement?.textContent?.trim()).toBe("Delete file…");
      await fireEvent.keyDown(menu, { key: "Escape" });
      expect(screen.queryByRole("menu")).toBeNull();
      expect(document.activeElement).toBe(grid);
    });

    it("shows the actions of the toolbar only for a selection", async () => {
      expect(screen.queryByRole("group", { name: "Selected downloads" })).toBeNull();
      expect(screen.getByRole("button", { name: "Pause all" })).toBeTruthy();
      await fireEvent.click(rowOf("distro"));
      const bar = await screen.findByRole("group", { name: "Selected downloads" });
      const names = within(bar).getAllByRole("button").map((b) => b.textContent?.trim());
      // A torrent that runs: no resume, and no remote takes its address.
      expect(names).toEqual(["Pause", "Remove from list"]);
      await fireEvent.click(within(bar).getByRole("button", { name: "Pause" }));
      expect(sent("pause_download")).toEqual(["d"]);
    });

    it("opens a complete file with a double click or Enter, and shows details otherwise", async () => {
      await fireEvent.dblClick(rowOf("book.pdf"));
      expect(sent("open_file")).toEqual(["c"]);
      expect(screen.queryByRole("complementary", { name: "Download details" })).toBeNull();
      const grid = screen.getByRole("grid");
      await fireEvent.click(rowOf("book.pdf"));
      await fireEvent.keyDown(grid, { key: "Enter" });
      expect(sent("open_file")).toEqual(["c", "c"]);
      await fireEvent.dblClick(rowOf("gone.zip"));
      expect(sent("open_file")).toEqual(["c", "c"]);
      expect(await screen.findByRole("complementary", { name: "Download details" })).toBeTruthy();
    });

    it("says in the row why a download failed, and that a file is gone", () => {
      const failed = within(rowOf("broken.deb"));
      const reason = failed.getByText("The server does not answer.");
      expect(reason.title).toContain("connect timeout");
      const gone = within(rowOf("gone.zip"));
      expect(gone.getByText("File missing")).toBeTruthy();
      expect(gone.getByText("The file was moved or deleted.")).toBeTruthy();
      expect(gone.queryByLabelText("Open")).toBeNull();
    });

    it("takes a link that is dropped on the window, and no file", async () => {
      const drop = (data: Record<string, string>) => {
        const event = new Event("drop", { bubbles: true, cancelable: true });
        Object.assign(event, {
          dataTransfer: { types: Object.keys(data), getData: (type: string) => data[type] ?? "" },
        });
        window.dispatchEvent(event);
        return event;
      };
      expect(drop({ Files: "" }).defaultPrevented).toBe(true);
      expect(await screen.findByText("Only links can be dropped here.")).toBeTruthy();
      drop({ "text/uri-list": "# from a page\r\nhttps://example.com/dropped.zip\r\n" });
      expect(await screen.findByDisplayValue("https://example.com/dropped.zip")).toBeTruthy();
    });

    it("offers quick actions in the row", async () => {
      const book = within(rowOf("book.pdf"));
      expect(book.queryByLabelText("Pause")).toBeNull();
      await fireEvent.click(book.getByLabelText("Open"));
      await fireEvent.click(book.getByLabelText("Show in folder"));
      await fireEvent.click(within(rowOf("film.mkv")).getByLabelText("Resume"));
      expect(sent("open_file")).toEqual(["c"]);
      expect(sent("reveal_in_folder")).toEqual(["c"]);
      expect(sent("resume_download")).toEqual(["a"]);
    });

    it("shows rare filters only when they hold something, and Settings always", async () => {
      const nav = within(screen.getByRole("navigation"));
      expect(nav.getByRole("button", { name: /^Failed/ })).toBeTruthy();
      expect(nav.queryByRole("button", { name: /Needs attention|Cancelled/ })).toBeNull();
      const chip = nav.getByRole("button", { name: /^torrent/ });
      await fireEvent.click(chip);
      expect(chip.getAttribute("aria-pressed")).toBe("true");
      await fireEvent.click(nav.getByRole("button", { name: "Collapse sidebar" }));
      await fireEvent.click(nav.getByRole("button", { name: "Settings" }));
      expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
    });
  });

  it("notices a daemon that is ready while the window asks for its state", async () => {
    let tell: ((event: { payload: unknown }) => void) | undefined;
    listenMock.mockImplementation(async (name: string, callback: typeof tell) => {
      if (name === "daemon-connection") tell = callback;
      return () => {};
    });
    const answer = invokeMock.getMockImplementation();
    invokeMock.mockImplementation(async (cmd: string, args: unknown) => {
      if (cmd !== "get_connection_state") return answer?.(cmd, args);
      // The answer is from before the event, and arrives after it.
      tell?.({ payload: { state: "connected", daemonVersion: "0.1.0", portable: false } });
      return { state: "starting" };
    });
    render(App);
    const grid = await screen.findByRole("grid", { name: "Downloads" });
    await waitFor(() => expect(grid.getAttribute("aria-rowcount")).toBe("50000"));
    expect(screen.queryByText("Starting…")).toBeNull();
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
          welcomeSeen: true,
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
      if (cmd === "native_host_status" || cmd === "list_sidecars") return [];
      return null;
    });

    render(App);
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText(/Downloads are not running/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });
});
