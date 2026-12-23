import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import AddUrlDialog from "./components/AddUrlDialog.svelte";
import InspectorDrawer from "./components/InspectorDrawer.svelte";
import SettingsModal from "./components/SettingsModal.svelte";
import { headersToSend, isSensitiveHeader } from "./requestHeaders";
import { ACTIONS, describeEvidence, explainCause } from "./slowness";
import type {
  AddUrlArgs,
  CurlImportView,
  DownloadDiagnostics,
  DownloadRow,
  SettingsPatchDto,
  SlowCause,
} from "./types";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const row: DownloadRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Running",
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

const imported: CurlImportView = {
  url: "https://example.com/file.iso",
  headers: [
    { name: "Cookie", value: "SENTINEL-COOKIE" },
    { name: "Accept", value: "*/*" },
  ],
  filename: "saved.iso",
  warnings: ["`--insecure` is ignored: certificates are always checked."],
};

function openDialog(overrides: Record<string, unknown> = {}) {
  const onSubmit = vi.fn(async (args: AddUrlArgs) => void args);
  const onParseCurl = vi.fn(async (command: string) => (void command, imported));
  const props = {
    open: true,
    onClose: vi.fn(),
    onSubmit,
    onPickDirectory: async () => null,
    loadRecentFolders: async () => ["D:/ISOs", "E:/Media"],
    onParseCurl,
    ...overrides,
  };
  const view = render(AddUrlDialog, props);
  return { onSubmit, onParseCurl, props, ...view };
}

const field = (name: string | RegExp) => screen.getByLabelText<HTMLInputElement>(name);
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const add = () => fireEvent.click(button("Add download"));

async function importCommand() {
  await fireEvent.click(button("Import cURL"));
  await fireEvent.input(field(/Paste a command/), { target: { value: "curl https://x" } });
  await fireEvent.click(button("Read command"));
  await screen.findByText(/nothing has been added yet/);
}

describe("header rules", () => {
  it("hides credentials and headers without a name", () => {
    for (const name of [
      "Authorization",
      "proxy-authorization",
      "COOKIE",
      "X-Auth",
      "X-Csrf-Token",
      "X-Api-Key",
      "Client-Secret",
      "",
    ]) {
      expect(isSensitiveHeader(name), name).toBe(true);
    }
    for (const name of ["Accept", "Referer", "User-Agent"]) {
      expect(isSensitiveHeader(name), name).toBe(false);
    }
  });

  it("drops empty lines and leaves a line break for the check in Rust", () => {
    expect(
      headersToSend([
        { key: 1, name: "", value: " " },
        { key: 2, name: " Accept ", value: " a " },
        { key: 3, name: "X-A\n", value: "b" },
      ]),
    ).toEqual([
      { name: "Accept", value: "a" },
      { name: "X-A\n", value: "b" },
    ]);
  });
});

describe("AddUrlDialog", () => {
  it("offers recent folders and saves to the chosen one", async () => {
    const { onSubmit } = openDialog({ initialUrl: "https://example.com/a" });
    const select = await screen.findByLabelText<HTMLSelectElement>("Recent folders");
    expect(within(select).getAllByRole("option")).toHaveLength(3);
    await fireEvent.change(select, { target: { value: "E:/Media" } });
    await add();
    expect(onSubmit).toHaveBeenCalledWith({
      url: "https://example.com/a",
      destDir: "E:/Media",
      startPaused: false,
    });
  });

  it("offers at most five folders, and none when the daemon knows none", async () => {
    openDialog({ loadRecentFolders: async () => ["a", "b", "c", "d", "e", "f"] });
    const select = await screen.findByLabelText<HTMLSelectElement>("Recent folders");
    expect(within(select).getAllByRole("option")).toHaveLength(6);
    cleanup();
    openDialog({ loadRecentFolders: async () => [] });
    await Promise.resolve();
    expect(screen.queryByLabelText("Recent folders")).toBeNull();
  });

  it("masks credentials until they are shown", async () => {
    openDialog();
    await fireEvent.click(button("Add header"));
    expect(field("Value of header 1").type).toBe("password");
    await fireEvent.input(field("Name of header 1"), { target: { value: "Accept" } });
    expect(field("Value of Accept").type).toBe("text");
    await fireEvent.input(field("Name of header 1"), { target: { value: "Authorization" } });
    expect(field("Value of Authorization").type).toBe("password");

    const show = button("Show value of Authorization");
    expect(show.getAttribute("aria-pressed")).toBe("false");
    await fireEvent.click(show);
    expect(field("Value of Authorization").type).toBe("text");
    expect(show.getAttribute("aria-pressed")).toBe("true");
    await fireEvent.click(show);
    expect(field("Value of Authorization").type).toBe("password");
    await fireEvent.click(button("Remove Authorization"));
    expect(screen.queryByLabelText(/^Value of/)).toBeNull();
  });

  it("refuses a pasted header with a line break", async () => {
    openDialog();
    await fireEvent.click(button("Add header"));
    const paste = (text: string) =>
      fireEvent.paste(field("Value of header 1"), { clipboardData: { getData: () => text } });
    expect(await paste("a\r\nHost: b.test")).toBe(false);
    expect(screen.getByRole("alert").textContent).toContain("line break");
    expect(await paste("copied with its end\n")).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("explains a refused header and keeps the dialog open", async () => {
    const onSubmit = vi.fn(async () => {
      throw { kind: "validation", message: "The header `Host` cannot be set." };
    });
    const { props } = openDialog({ initialUrl: "https://example.com/a", onSubmit });
    await add();
    expect((await screen.findByRole("alert")).textContent).toContain("`Host` cannot be set");
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("fills in a pasted command for review and never submits it", async () => {
    const { onSubmit, onParseCurl } = openDialog();
    await importCommand();
    expect(onParseCurl).toHaveBeenCalledTimes(1);
    expect(field("URL").value).toBe(imported.url);
    expect(field("File name (optional)").value).toBe("saved.iso");
    expect(field("Value of Cookie").type).toBe("password");
    expect(field("Value of Accept").type).toBe("text");
    const review = screen.getAllByRole("status").find((e) => e.textContent?.includes("Command read"));
    expect(review?.textContent).toContain("--insecure");
    expect(screen.queryByLabelText(/Paste a command/)).toBeNull();
    expect(onSubmit).not.toHaveBeenCalled();

    await add();
    expect(onSubmit).toHaveBeenCalledExactlyOnceWith({
      url: imported.url,
      startPaused: false,
      filename: "saved.iso",
      headers: imported.headers,
    });
  });

  it("reads a command that is pasted into the address field", async () => {
    const { onSubmit, onParseCurl } = openDialog();
    const text = "curl 'https://example.com/file.iso' -H 'Cookie: a=b'";
    const goesOn = await fireEvent.paste(field("URL"), { clipboardData: { getData: () => text } });
    expect(goesOn).toBe(false);
    expect(onParseCurl).toHaveBeenCalledWith(text);
    await screen.findByText(/nothing has been added yet/);
    expect(onSubmit).not.toHaveBeenCalled();
  });

  it("shows why a command is refused and changes nothing", async () => {
    openDialog({
      initialUrl: "https://example.com/before",
      onParseCurl: async () => {
        throw { kind: "validation", message: "The option `--data` is refused." };
      },
    });
    await fireEvent.click(button("Import cURL"));
    await fireEvent.input(field(/Paste a command/), { target: { value: "curl -d x" } });
    await fireEvent.click(button("Read command"));
    expect((await screen.findByRole("alert")).textContent).toContain("--data");
    expect(field("URL").value).toBe("https://example.com/before");
  });

  it("forgets header values after adding and never stores them", async () => {
    const stored = vi.spyOn(Storage.prototype, "setItem");
    const { rerender, props } = openDialog();
    await importCommand();
    await add();
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    await rerender({ ...props, open: false });
    await rerender({ ...props, open: true });
    expect(screen.queryByLabelText("Value of Cookie")).toBeNull();
    expect(field("File name (optional)").value).toBe("");
    expect(document.body.innerHTML).not.toContain("SENTINEL");
    expect(stored).not.toHaveBeenCalled();
    expect(sessionStorage.length + localStorage.length).toBe(0);
    stored.mockRestore();
  });

  it("drops an import that finishes after the dialog was closed", async () => {
    let finish: (view: CurlImportView) => void = () => {};
    const slow = () => new Promise<CurlImportView>((resolve) => (finish = resolve));
    const { rerender, props } = openDialog({ onParseCurl: slow });
    await fireEvent.click(button("Import cURL"));
    await fireEvent.input(field(/Paste a command/), { target: { value: "curl x" } });
    await fireEvent.click(button("Read command"));
    await rerender({ ...props, open: false });
    await rerender({ ...props, open: true });
    finish(imported);
    await Promise.resolve();
    await Promise.resolve();
    expect(field("URL").value).toBe("");
    expect(screen.queryByLabelText("Value of Cookie")).toBeNull();
  });
});

const slow = (over: Partial<DownloadDiagnostics>): DownloadDiagnostics => ({
  id: row.id,
  state: "Running",
  cause: "unknown",
  evidence: {},
  ...over,
});

function inspect(over: Record<string, unknown>) {
  const noop = () => {};
  const props = {
    open: true,
    dock: "bottom",
    heightPx: 260,
    row,
    detail: null,
    liveSegments: null,
    logs: [],
    onClose: noop,
    onHeightChange: noop,
    onDockToggle: noop,
    onPause: noop,
    onResume: vi.fn(),
    onRestartFromZero: noop,
    onCancel: noop,
    onOpenFile: noop,
    onRevealInFolder: noop,
    onVerify: async () => null,
    onOpenRefresh: noop,
    onOpenRelink: noop,
    onDelete: noop,
    onCopy: noop,
    onOpenSettings: vi.fn(),
    loadDiagnostics: vi.fn(async () => slow({})),
    ...over,
  };
  return { props, ...render(InspectorDrawer, props as never) };
}

const why = () => screen.findByRole("region", { name: "Why is this slow?" });

describe("Why is this slow?", () => {
  it("shows the user's limit with numbers and a link to the setting", async () => {
    const { props } = inspect({
      loadDiagnostics: async () =>
        slow({
          cause: "user_speed_limit",
          action: "change_speed_limit",
          evidence: { speed_bps: 2_000_000, limit_bps: 2_000_000, limit_wait_pct: 97 },
        }),
    });
    const region = await why();
    await within(region).findByText("Your speed limit of 2.0 MB/s holds it back.");
    expect(region.textContent).toContain("97% waiting for the speed limit");
    await fireEvent.click(within(region).getByRole("button", { name: "Change speed limit" }));
    expect(props.onOpenSettings).toHaveBeenCalledWith("general");
  });

  it("says unknown when it is unknown, and offers nothing", async () => {
    inspect({});
    const region = await why();
    await within(region).findByText(/^Unknown: there is not enough evidence/);
    expect(within(region).queryByRole("button")).toBeNull();
  });

  it("has words for every cause and every action", () => {
    const causes: SlowCause[] = [
      "user_speed_limit",
      "schedule_speed_limit",
      "rtt_bufferbloat",
      "server_per_conn_cap",
      "server_throttling",
      "disk_backpressure",
      "metered_paused",
      "retries",
      "low_peer_count",
      "not_slow",
      "unknown",
    ];
    const texts = causes.map((cause) => explainCause(slow({ cause, evidence: { limit_bps: 1e6 } })));
    expect(new Set(texts).size).toBe(causes.length);
    expect(texts.filter((t) => t.startsWith("Unknown"))).toHaveLength(1);
    expect(Object.keys(ACTIONS)).toHaveLength(5);
    expect(describeEvidence(slow({}))).toEqual([]);
    expect(
      describeEvidence(slow({ evidence: { http_status: 429, retry_in_secs: 7, retries: 1 } })),
    ).toEqual(["HTTP 429", "next attempt in 7 s", "1 retry"]);
  });

  it("asks only while the section is visible", async () => {
    vi.useFakeTimers();
    const { props, unmount } = inspect({});
    await vi.advanceTimersByTimeAsync(4100);
    expect(props.loadDiagnostics).toHaveBeenCalledTimes(3);
    await fireEvent.click(button2("Segments"));
    await vi.advanceTimersByTimeAsync(6000);
    expect(props.loadDiagnostics).toHaveBeenCalledTimes(3);
    unmount();

    const paused = inspect({ row: { ...row, state: "Paused" } });
    await vi.advanceTimersByTimeAsync(4100);
    expect(paused.props.loadDiagnostics).not.toHaveBeenCalled();
  });

  it("names a metered pause and resumes anyway", async () => {
    const metered = { ...row, state: "Paused", pauseReason: "metered" } as DownloadRow;
    const { props } = inspect({
      row: metered,
      loadDiagnostics: async () =>
        slow({ state: "Paused", cause: "metered_paused", action: "resume_anyway" }),
    });
    expect(screen.getByText("Metered pause")).toBeTruthy();
    const region = await why();
    await fireEvent.click(await within(region).findByRole("button", { name: "Resume anyway" }));
    expect(props.onResume).toHaveBeenCalledWith(metered);
    expect(screen.getAllByRole("button", { name: "Resume anyway" })).toHaveLength(2);
  });

  it("shows how far the assembly is", () => {
    inspect({ row: { ...row, state: "Finalizing" } });
    const badge = screen.getByText(/^Finalizing/);
    expect(badge.textContent?.replace(/\s+/g, " ").trim()).toBe("Finalizing 37%");
  });
});

const button2 = (name: string) => screen.getByRole("tab", { name });

describe("metered setting", () => {
  it("is off by default and is saved", async () => {
    const save = vi.fn(async (patch: SettingsPatchDto) => void patch);
    const props = {
      open: true,
      settings: {
        defaultDestDir: "D:/Downloads",
        maxConcurrentDownloads: 4,
        defaultMaxConnsPerDownload: 8,
        writeBufferMb: 16,
        globalMaxBps: null,
        http3Mode: "auto",
        overwriteExisting: false,
        sqliteSynchronousFull: false,
        pauseOnMetered: false,
      },
      silentMode: false,
      portable: null,
      rules: [],
      schedule: { enabled: false, slots: [], adaptive: {} },
      onClose: () => {},
      onSaveSettings: save,
    };
    render(SettingsModal, props as never);
    const box = screen.getByRole<HTMLInputElement>("checkbox", { name: /metered connections/ });
    expect(box.checked).toBe(false);
    // An older daemon gets no field that it does not know, as long as the user leaves them alone.
    await fireEvent.click(button("Save settings"));
    const unchanged = save.mock.calls[0]?.[0] ?? {};
    expect(unchanged).toMatchObject({ globalMaxBps: null });
    expect(unchanged).not.toHaveProperty("pauseOnMetered");
    expect(unchanged).not.toHaveProperty("overflowDir");
    await waitFor(() => expect(button("Save settings").hasAttribute("disabled")).toBe(false));
    await fireEvent.click(box);
    await fireEvent.click(button("Save settings"));
    expect(save.mock.calls[1]?.[0]).toMatchObject({ pauseOnMetered: true, globalMaxBps: null });
  });
});
