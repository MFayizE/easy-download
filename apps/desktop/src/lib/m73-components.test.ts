import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import AddUrlDialog from "./components/AddUrlDialog.svelte";
import InspectorDrawer from "./components/InspectorDrawer.svelte";
import SettingsModal from "./components/SettingsModal.svelte";
import { headersToSend, isSensitiveHeader } from "./requestHeaders";
import { ACTIONS, describeEvidence, explainCause } from "./slowness";
import type {
  AddUrlArgs,
  AddUrlResult,
  CurlImportView,
  DownloadDiagnostics,
  DownloadRow,
  SettingsPatchDto,
  SlowCause,
} from "./types";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

afterEach(() => {
  cleanup();
  invokeMock.mockReset();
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

const added: AddUrlResult = { id: "1", state: "Queued", duplicateOf: null };

/** Answers the commands of the dialog; `overrides` replaces an answer, or fails if it throws. */
function openDialog(
  initialText = "",
  overrides: Record<string, (args: never) => unknown> = {},
) {
  const answers: Record<string, (args: never) => unknown> = {
    get_recent_folders: () => ["D:/ISOs", "E:/Media"],
    parse_curl_command: () => imported,
    pick_directory: () => ({ path: "F:/Picked" }),
    add_url: () => added,
    enqueue_torrent: () => added,
    enqueue_stream: () => added,
    enqueue_torrent_file: () => ({ cancelled: false, added }),
    enqueue_metalink_file: () => ({ cancelled: true, added: null }),
    ...overrides,
  };
  invokeMock.mockImplementation(async (cmd: string, payload?: { args: never }) =>
    answers[cmd]?.(payload?.args as never),
  );
  const props = { initialText, onClose: vi.fn(), onAdded: vi.fn() };
  return { props, ...render(AddUrlDialog, props) };
}

const sent = (cmd: string) =>
  invokeMock.mock.calls.filter(([name]) => name === cmd).map(([, payload]) => payload.args);
const refuse = (message: string) => () => {
  throw { kind: "validation", message };
};
const field = (name: string | RegExp) => screen.getByLabelText<HTMLInputElement>(name);
const input = () => field("Links, a magnet link or a curl command");
const type = (text: string) => fireEvent.input(input(), { target: { value: text } });
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const add = () => fireEvent.click(button("Add download"));

async function importCommand() {
  await type("curl https://x");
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

describe("Smart add dialog (M8.2)", () => {
  const LINK = "https://example.com/a";

  it("adds one link to a recent folder with one click", async () => {
    const { props } = openDialog(LINK);
    await fireEvent.click(await screen.findByRole("button", { name: "E:/Media" }));
    expect(button("E:/Media").getAttribute("aria-pressed")).toBe("true");
    await add();
    expect(sent("add_url")).toEqual([{ url: LINK, destDir: "E:/Media", startPaused: false }]);
    expect(props.onAdded).toHaveBeenCalledWith([added]);
    expect(props.onClose).toHaveBeenCalled();
  });

  it("offers at most five folders, and none when the daemon knows none", async () => {
    openDialog("", { get_recent_folders: () => ["a", "b", "c", "d", "e", "f"] });
    const group = await screen.findByRole("group", { name: "Recent folders" });
    expect(within(group).getAllByRole("button")).toHaveLength(5);
    cleanup();
    openDialog("", { get_recent_folders: () => [] });
    await Promise.resolve();
    expect(screen.queryByRole("group", { name: "Recent folders" })).toBeNull();
  });

  it("adds the good lines of a batch and says why the others were refused", async () => {
    const { props } = openDialog("", {
      add_url: ({ url }: AddUrlArgs) =>
        url.endsWith("/full") ? refuse("The disk is full.")() : added,
    });
    await type("https://a.test/1\nnot a link\nhttps://b.test/full\nhttps://b.test/2");
    expect(screen.getByText("3 links, 1 not usable")).toBeTruthy();
    await fireEvent.click(button("Add 3 downloads"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("2 added, 2 not added");
    expect(alert.textContent).toContain("This is not a link");
    expect(alert.textContent).toContain("The disk is full.");
    expect(props.onAdded).toHaveBeenCalledWith([added, added]);
    expect(props.onClose).not.toHaveBeenCalled();
    // Trying again must not add the good ones twice.
    expect(input().value).toBe("not a link\nhttps://b.test/full");
  });

  it.each(["javascript:alert(1)", "file:///C:/secret.txt"])("refuses %s", async (text) => {
    openDialog(text);
    await add();
    expect((await screen.findByRole("alert")).textContent).toMatch(/cannot|this computer/);
    expect(sent("add_url")).toEqual([]);
  });

  it("adds a magnet link and hides what it has no use for", async () => {
    const { props } = openDialog("magnet:?xt=urn:btih:0123");
    expect(screen.getByText("Magnet link")).toBeTruthy();
    await fireEvent.click(screen.getByText("Advanced"));
    for (const name of [/checksum/i, /Allowed hosts/, /File name/, /Start paused/]) {
      expect(screen.queryByLabelText(name)).toBeNull();
    }
    expect(screen.queryByRole("button", { name: "Add header" })).toBeNull();
    await add();
    expect(sent("enqueue_torrent")).toEqual([{ magnetOrTorrentB64: "magnet:?xt=urn:btih:0123" }]);
    expect(props.onClose).toHaveBeenCalled();
  });

  it("lets Rust pick a torrent or Metalink file and sends no path", async () => {
    const { props } = openDialog();
    await fireEvent.click(button("Metalink file…"));
    await waitFor(() => expect(sent("enqueue_metalink_file")).toEqual([{}]));
    expect(props.onClose).not.toHaveBeenCalled();

    await fireEvent.input(field(/Destination folder/), { target: { value: "D:/Typed" } });
    await fireEvent.click(button("Torrent file…"));
    expect((await screen.findByRole("alert")).textContent).toContain("Browse…");
    expect(sent("enqueue_torrent_file")).toEqual([]);

    await fireEvent.click(await screen.findByRole("button", { name: "E:/Media" }));
    await fireEvent.click(button("Torrent file…"));
    await waitFor(() => expect(props.onAdded).toHaveBeenCalledWith([added]));
    await waitFor(() => expect(sent("enqueue_torrent_file")).toEqual([{ folder: { recent: 1 } }]));
  });

  it("adds a stream with the chosen quality and audio", async () => {
    const url = "https://example.com/live/index.m3u8?t=1";
    openDialog(url, {
      inspect_stream: () => ({
        supported: true,
        reason: null,
        drmProtected: false,
        kind: "hls",
        variants: [
          { id: 0, width: 1920, height: 1080, bandwidth: 5_000_000, codecs: null, supported: true },
          { id: 1, width: 1280, height: 720, bandwidth: 2_500_000, codecs: null, supported: true },
        ],
        audio: [
          { id: 0, name: "English", language: "en", default: false },
          { id: 1, name: "Deutsch", language: "de", default: true },
        ],
        durationMs: 600_000,
        estimatedBytes: null,
      }),
    });
    await fireEvent.click(screen.getByText("Advanced"));
    expect(screen.queryByLabelText(/Expected checksum/)).toBeNull();
    expect(screen.queryByLabelText(/Allowed hosts/)).toBeNull();
    await fireEvent.click(button("Inspect stream"));
    const quality = await screen.findByLabelText<HTMLSelectElement>("Video quality");
    expect(field("Audio").value).toBe("1");
    await fireEvent.change(quality, { target: { value: "1" } });
    await fireEvent.click(button("Browse…"));
    await waitFor(() => expect(field(/Destination folder/).value).toBe("F:/Picked"));
    await add();
    expect(sent("enqueue_stream")).toEqual([
      { url, startPaused: false, folder: "picked", variantId: 1, audioId: 1 },
    ]);
  });

  it("does not download a protected stream", async () => {
    openDialog("https://example.com/a.mpd", {
      inspect_stream: () => ({
        supported: false,
        reason: "drm",
        drmProtected: true,
        kind: "dash",
        variants: [],
        audio: [],
        durationMs: null,
        estimatedBytes: null,
      }),
    });
    await fireEvent.click(button("Inspect stream"));
    expect((await screen.findByRole("alert")).textContent).toContain("DRM");
    expect((button("Add download") as HTMLButtonElement).disabled).toBe(true);
  });

  it("sends the checksum and the allowed hosts of a link", async () => {
    openDialog(LINK);
    await fireEvent.click(screen.getByText("Advanced"));
    await fireEvent.input(field(/Expected checksum/), { target: { value: " ab12 " } });
    await fireEvent.input(field(/Allowed hosts/), { target: { value: "example.com, cdn.test" } });
    await fireEvent.click(field("Start paused"));
    await add();
    expect(sent("add_url")).toEqual([
      {
        url: LINK,
        startPaused: true,
        allowedHosts: ["example.com", "cdn.test"],
        expectedChecksum: { algo: "sha256", hex: "ab12" },
      },
    ]);
  });

  it("sends headers to one website only", async () => {
    openDialog();
    await importCommand();
    await type("https://a.test/1\nhttps://b.test/2");
    await fireEvent.click(button("Add 2 downloads"));
    await waitFor(() => expect(sent("add_url")).toHaveLength(2));
    expect(JSON.stringify(sent("add_url"))).not.toContain("SENTINEL");
  });

  it("masks credentials until they are shown", async () => {
    openDialog(LINK);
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
    openDialog(LINK);
    await fireEvent.click(button("Add header"));
    const paste = (text: string) =>
      fireEvent.paste(field("Value of header 1"), { clipboardData: { getData: () => text } });
    expect(await paste("a\r\nHost: b.test")).toBe(false);
    expect(screen.getByRole("alert").textContent).toContain("line break");
    expect(await paste("copied with its end\n")).toBe(true);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("explains a refused header and keeps the dialog open", async () => {
    const { props } = openDialog(LINK, { add_url: refuse("The header `Host` cannot be set.") });
    await add();
    expect((await screen.findByRole("alert")).textContent).toContain("`Host` cannot be set");
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("fills in a command for review and never submits it", async () => {
    openDialog();
    await importCommand();
    expect(sent("parse_curl_command")).toHaveLength(1);
    expect(input().value).toBe(imported.url);
    expect(field("File name (optional)").value).toBe("saved.iso");
    expect(field("Value of Cookie").type).toBe("password");
    expect(field("Value of Accept").type).toBe("text");
    const review = screen.getAllByRole("status").find((e) => e.textContent?.includes("Command read"));
    expect(review?.textContent).toContain("--insecure");
    expect(sent("add_url")).toEqual([]);

    await add();
    expect(sent("add_url")).toEqual([
      {
        url: imported.url,
        startPaused: false,
        filename: "saved.iso",
        headers: imported.headers,
      },
    ]);
  });

  it("reads a command that is pasted into the field", async () => {
    openDialog();
    const command = "curl 'https://example.com/file.iso' \\\n -H 'Cookie: a=b'";
    const goesOn = await fireEvent.paste(input(), { clipboardData: { getData: () => command } });
    expect(goesOn).toBe(false);
    expect(sent("parse_curl_command")).toEqual([{ command }]);
    await screen.findByText(/nothing has been added yet/);
    expect(sent("add_url")).toEqual([]);
  });

  it("shows why a command is refused and changes nothing", async () => {
    openDialog("", { parse_curl_command: refuse("The option `--data` is refused.") });
    await type("curl -d x https://x");
    await fireEvent.click(button("Read command"));
    expect((await screen.findByRole("alert")).textContent).toContain("--data");
    expect(input().value).toBe("curl -d x https://x");
  });

  it("forgets header values when it closes and never stores them", async () => {
    const stored = vi.spyOn(Storage.prototype, "setItem");
    const { unmount } = openDialog();
    await importCommand();
    unmount();
    openDialog(LINK);
    expect(screen.queryByLabelText("Value of Cookie")).toBeNull();
    expect(field("File name (optional)").value).toBe("");
    expect(document.body.innerHTML).not.toContain("SENTINEL");
    expect(stored).not.toHaveBeenCalled();
    expect(sessionStorage.length + localStorage.length).toBe(0);
    stored.mockRestore();
  });

  it("adds a link that arrives later below the first one", async () => {
    const { rerender, props } = openDialog(LINK);
    await rerender({ ...props, initialText: "https://example.com/b" });
    expect(input().value).toBe(`${LINK}\nhttps://example.com/b`);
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
