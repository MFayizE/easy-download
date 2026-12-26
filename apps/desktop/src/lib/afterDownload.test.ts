/** Archives, conversion, queues and mirrors: what the user chooses, and what the daemon is told. */
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mockActions, noWork } from "./__fixtures__/details";
import { shortWork } from "./checkLabels";
import AddUrlDialog from "./components/dialogs/AddUrlDialog.svelte";
import ConvertDialog from "./components/dialogs/ConvertDialog.svelte";
import ExtractDialog from "./components/dialogs/ExtractDialog.svelte";
import QueueDialog from "./components/dialogs/QueueDialog.svelte";
import ArchivePasswords from "./components/settings/ArchivePasswords.svelte";
import QueueSettings from "./components/settings/QueueSettings.svelte";
import { Deck } from "./deck.svelte";
import { wishFor } from "./extractChoice";
import { canHavePassword, isArchive } from "./fileKind";
import { parseClock } from "./format";
import { Helpers } from "./helpers.svelte";
import { api } from "./ipc";
import { Notices } from "./notices.svelte";
import { Preferences } from "./preferences.svelte";
import { newQueueId, queueNote, queueRules } from "./queues";
import { commandsFor } from "./rowActions";
import { areMirrors, readInput } from "./smartAdd";
import type { DownloadRow, QueueDto, SettingsViewDto, SidecarStatusDto } from "./types";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

/** The answers of the daemon. A test replaces what it is about. */
let answers: Record<string, (args: never) => unknown>;
const sent = (command: string) =>
  invokeMock.mock.calls.filter(([name]) => name === command).map(([, payload]) => payload?.args);
const button = (name: string | RegExp) => screen.getByRole("button", { name });
const refuse = (message: string) => () => {
  throw { kind: "validation", message };
};

const row = (over: Partial<DownloadRow> = {}): DownloadRow => ({
  id: "a",
  state: "Completed",
  url: "https://www.example.com/photos.zip",
  filename: "photos.zip",
  destDir: "D:/Downloads",
  totalBytes: 1000,
  downloadedBytes: 1000,
  category: "Archives",
  filePresence: "Present",
  errorCode: null,
  createdAt: 1,
  updatedAt: 2,
  completedAt: 2,
  ...over,
});
const loading = { state: "Running", filePresence: "NotFinalized" } as const;
const night: QueueDto = {
  id: "night",
  name: "Night",
  maxConcurrent: 1,
  maxBps: null,
  startHour: 23,
  endHour: 7,
  enabled: true,
};
const postproc = (over = {}, passwords: string[] = []) => ({
  settings: { auto_extract: false, delete_archive_after_extract: false, ...over },
  vault_configured: { archive_passwords: passwords },
});
const helper = (name: string, installed: boolean) =>
  ({ name, installed, below_minimum: false, managed_install: true }) as SidecarStatusDto;

let helpers: Helpers;

beforeEach(() => {
  answers = {
    get_postproc_settings: () => postproc(),
    list_sidecars: () => [],
    get_recent_folders: () => [],
    search_history: () => ({ items: [] }),
    add_url: () => ({ id: "new", state: "Queued", duplicateOf: null }),
  };
  invokeMock.mockImplementation(async (name: string, payload?: { args: never }) =>
    answers[name]?.(payload?.args as never),
  );
  helpers = new Helpers(new Preferences());
});
afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

describe("what can be done with a download", () => {
  const labels = (rows: DownloadRow[], work = noWork()) =>
    commandsFor(rows, rows.map((r) => r.id), mockActions(), work).map((c) => c.label);

  it("offers to extract an archive, now or when it is complete", () => {
    expect(labels([row()])).toContain("Extract…");
    expect(labels([row(loading)])).toContain("Extract when done…");
    expect(labels([row({ filename: "film.mp4" })]).join()).not.toContain("Extract");
    expect(labels([row({ state: "Failed", filePresence: "NotFinalized" })]).join()).not.toContain("Extract");
    expect(labels([row(), row({ id: "b" })])).toContain("Extract 2…");
  });

  it("offers to leave a planned archive alone, and to stop what goes on", () => {
    const planned = labels([row(loading)], noWork({ willExtract: () => true }));
    expect(planned).toContain("Do not extract");
    expect(planned.join()).not.toContain("Extract when done");
    const busy = labels([row()], noWork({ doing: new Map([["a", "Extracting"]]) }));
    expect(busy).toContain("Stop this work");
    expect(busy).not.toContain("Extract…");
  });

  it("offers to convert complete films and music, one at a time", () => {
    const film = row({ filename: "film.mkv", category: "Video" });
    expect(labels([film])).toContain("Convert or cut…");
    expect(labels([film, { ...film, id: "b" }]).join()).not.toContain("Convert");
    expect(labels([{ ...film, ...loading }]).join()).not.toContain("Convert");
  });

  it("offers to load again what is complete or cancelled and has an address", () => {
    expect(labels([row()])).toContain("Download again");
    expect(labels([row({ state: "Cancelled" })])).toContain("Download again");
    expect(labels([row(), row({ id: "b" })])).toContain("Download 2 again");
    expect(labels([row(loading)])).not.toContain("Download again");
    expect(labels([row({ state: "Failed" })])).not.toContain("Download again");
    const torrent = { category: "torrent", url: "https://torrent.local/ab" };
    expect(labels([row(torrent)])).toContain("Download again");
    expect(labels([row({ url: "metalink://film.mkv" })])).not.toContain("Download again");
  });

  it("offers the queues only when there are some", () => {
    expect(labels([row(loading)]).join()).not.toContain("queue");
    expect(labels([row(loading)], noWork({ queues: [night] }))).toContain("Move to queue…");
    expect(labels([row()], noWork({ queues: [night] })).join()).not.toContain("queue");
  });
});

describe("the choice for a new archive", () => {
  it("knows archives by their name", () => {
    for (const name of ["a.zip", "A.RAR", "b.tar.gz", "c.7z", "d.tar.zst"]) expect(isArchive(name), name).toBe(true);
    for (const name of ["a.exe", "zip", "photo.jpg"]) expect(isArchive(name), name).toBe(false);
    expect(canHavePassword("a.zip")).toBe(true);
    expect(canHavePassword("b.tar.gz")).toBe(false);
  });

  it("tells the daemon only what differs from the settings", () => {
    const wish = { extract: true, usual: false, password: "" };
    expect(wishFor("a.zip", wish)).toEqual({ extract: true });
    expect(wishFor("a.zip", { ...wish, usual: true })).toEqual({});
    expect(wishFor("a.zip", { extract: false, usual: true, password: "x" })).toEqual({ extract: false });
    expect(wishFor("a.zip", { extract: true, usual: true, password: "x" })).toEqual({ extract: true, password: "x" });
    expect(wishFor("a.tar.gz", { ...wish, password: "x" })).toEqual({ extract: true });
    expect(wishFor("a.iso", { ...wish, password: "x" })).toEqual({});
  });
});

describe("the dialog that extracts", () => {
  const open = (rows = [row()]) => {
    const props = { rows, helpers, onStarted: vi.fn(), onClose: vi.fn() };
    render(ExtractDialog, props);
    return props;
  };

  it("sends the password, and saves it only when the user wants that", async () => {
    answers.get_postproc_settings = () => postproc({}, ["example.com"]);
    const props = open();
    expect(await screen.findByText("Without one, your saved passwords are tried (1).")).toBeTruthy();
    const password = screen.getByLabelText<HTMLInputElement>(/^Password/);
    expect(password.type).toBe("password");
    await fireEvent.input(password, { target: { value: "open-sesame" } });
    await fireEvent.click(screen.getByRole("checkbox", { name: /Save this password/ }));
    await fireEvent.click(button("Extract"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    // The name is taken, so it gets a number.
    expect(sent("vault_set_secret")).toEqual([
      { kind: "archive_password", secret: "open-sesame", label: "example.com 2" },
    ]);
    expect(sent("extract_download")).toEqual([{ id: "a", deleteArchive: false, password: "open-sesame" }]);
    expect(props.onStarted).toHaveBeenCalledWith(["a"]);
  });

  it("starts as in the settings, and works without a password", async () => {
    answers.get_postproc_settings = () => postproc({ delete_archive_after_extract: true });
    const props = open([row(loading)]);
    const remove = screen.getByRole<HTMLInputElement>("checkbox", { name: "Delete the archive afterwards" });
    await waitFor(() => expect(remove.checked).toBe(true));
    await fireEvent.click(button("Extract when done"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("extract_download")).toEqual([{ id: "a", deleteArchive: true }]);
    expect(sent("vault_set_secret")).toEqual([]);
  });

  it("keeps the archives that did not work, and says why", async () => {
    answers.extract_download = ({ id }: { id: string }) => {
      if (id === "b") refuse("The file is not there.")();
    };
    const props = open([row(), row({ id: "b", filename: "two.zip" })]);
    await fireEvent.click(button("Extract"));
    expect((await screen.findByRole("alert")).textContent).toBe("The file is not there.");
    expect(props.onStarted).toHaveBeenCalledWith(["a"]);
    expect(props.onClose).not.toHaveBeenCalled();
    expect(screen.getByText("two.zip")).toBeTruthy();
  });

  it("asks for a program before it extracts a RAR archive", async () => {
    let approved = false;
    answers.list_sidecars = () => [helper("unrar", approved), helper("7z", false)];
    answers.pick_file = () => ({ path: "C:/Program Files/WinRAR/UnRAR.exe" });
    answers.approve_sidecar_path = () => (approved = true);
    open([row({ filename: "photos.rar" })]);
    await fireEvent.click(await screen.findByRole("button", { name: "Choose program…" }));
    await waitFor(() => expect(button("Extract")).toHaveProperty("disabled", false));
    expect(sent("approve_sidecar_path")).toMatchObject([{ name: "unrar" }]);
  });
});

describe("the dialog that converts", () => {
  const open = async (ffmpeg = true) => {
    answers.list_sidecars = () => [helper("ffmpeg", ffmpeg)];
    const props = {
      row: row({ filename: "film.mkv", category: "Video" }),
      helpers,
      onStarted: vi.fn(),
      onGetHelper: vi.fn(),
      onClose: vi.fn(),
    };
    render(ConvertDialog, props);
    await waitFor(() => expect(helpers.rows).toHaveLength(1));
    return props;
  };

  it("cuts between two times", async () => {
    const props = await open();
    await fireEvent.click(screen.getByRole("radio", { name: /Only a part/ }));
    await fireEvent.input(screen.getByLabelText("From"), { target: { value: "1:30" } });
    await fireEvent.input(screen.getByLabelText("To"), { target: { value: "0:10" } });
    await fireEvent.click(button("Cut"));
    expect((await screen.findByRole("alert")).textContent).toBe("The end must be after the start.");
    await fireEvent.input(screen.getByLabelText("To"), { target: { value: "1:02:03" } });
    await fireEvent.click(button("Cut"));
    await waitFor(() => expect(props.onStarted).toHaveBeenCalledWith(["a"]));
    expect(sent("extract_download")).toEqual([
      { id: "a", media: { kind: "cut", start_secs: 90, end_secs: 3723 } },
    ]);
  });

  it("leads to FFmpeg when it is not there", async () => {
    const props = await open(false);
    expect(button("Convert")).toHaveProperty("disabled", true);
    await fireEvent.click(button("Get FFmpeg…"));
    expect(props.onGetHelper).toHaveBeenCalled();
  });

  it("reads times as people write them", () => {
    expect(["90", "1:30", "1:02:03", " 0:05 "].map(parseClock)).toEqual([90, 90, 3723, 5]);
    expect(["", "1:75", "a", "1:2:3:4", "-5"].map(parseClock)).toEqual([null, null, null, null, null]);
  });
});

describe("queues", () => {
  it("say what they do", () => {
    expect(queueRules({ ...night, startHour: null, endHour: null, maxBps: 5_000_000 })).toBe("1 at a time, 5.0 MB/s");
    expect(queueRules({ ...night, enabled: false })).toMatch(/^1 at a time, .+ to .+, on hold$/);
    const waiting = row({ state: "Queued", queue: "night" });
    expect(queueNote(waiting, [night], 3)).toBe("Queue Night");
    expect(queueNote(waiting, [night], 12)).toMatch(/^Queue Night, starts at /);
    expect(queueNote(waiting, [{ ...night, enabled: false }], 3)).toBe("The queue Night is on hold");
    expect(queueNote(row({ queue: "night" }), [night], 3)).toBe("");
    expect(queueNote({ ...waiting, queue: null }, [night], 3)).toBe("");
  });

  it("get ids that are free and that the daemon takes", () => {
    expect(newQueueId("Large files!", [])).toBe("large-files");
    expect(newQueueId("Night", [night])).toBe("night-2");
    expect(newQueueId("Default", [])).toBe("default-2");
    expect(newQueueId("夜", [])).toBe("queue");
    expect(newQueueId("x".repeat(64), [])).toMatch(/^x{28}$/);
  });

  it("take a download from the dialog", async () => {
    const props = { rows: [row(loading)], queues: [night], onMoved: vi.fn(), onClose: vi.fn() };
    render(QueueDialog, props);
    await fireEvent.click(button("Move"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("resume_download")).toMatchObject([{ id: "a", queue: "night" }]);
    expect(props.onMoved).toHaveBeenCalled();
  });

  it("are added, changed and removed in the settings", async () => {
    const having = (queues: QueueDto[]) => ({ queues }) as unknown as SettingsViewDto;
    const onSave = vi.fn(async () => having([]));
    const { rerender } = render(QueueSettings, { settings: having([]), onSave });
    await fireEvent.click(button("Add queue"));
    await fireEvent.input(screen.getByLabelText("Name of the queue"), { target: { value: " Night " } });
    await fireEvent.click(screen.getByRole("checkbox", { name: "Only at certain hours" }));
    await fireEvent.click(button("Add queue"));
    expect(onSave).toHaveBeenLastCalledWith({ queues: [night] });

    await rerender({ settings: having([night]), onSave });
    await fireEvent.click(await screen.findByRole("switch", { name: "Start downloads of Night" }));
    expect(onSave).toHaveBeenLastCalledWith({ queues: [{ ...night, enabled: false }] });
    await waitFor(() => expect(button("Edit Night")).toHaveProperty("disabled", false));
    await fireEvent.click(button("Edit Night"));
    await fireEvent.input(screen.getByLabelText("Speed limit in MB/s"), { target: { value: "2.5" } });
    await fireEvent.click(button("Save queue"));
    expect(onSave).toHaveBeenLastCalledWith({ queues: [{ ...night, maxBps: 2_500_000 }] });
    await waitFor(() => expect(button("Remove Night")).toHaveProperty("disabled", false));
    await fireEvent.click(button("Remove Night"));
    await waitFor(() => expect(onSave).toHaveBeenLastCalledWith({ queues: [] }));
  });
});

describe("saved passwords for archives", () => {
  it("are added and removed by name, and are not shown again", async () => {
    const onChanged = vi.fn(async () => {});
    render(ArchivePasswords, { names: ["example.com"], onChanged });
    const password = screen.getByLabelText<HTMLInputElement>("Password for archives");
    await fireEvent.input(screen.getByLabelText("Name of the password"), { target: { value: "Forum" } });
    await fireEvent.input(password, { target: { value: "open-sesame" } });
    await fireEvent.click(button("Add password"));
    expect(await screen.findByText("Saved the password Forum.")).toBeTruthy();
    expect(sent("vault_set_secret")).toEqual([
      { kind: "archive_password", label: "Forum", secret: "open-sesame" },
    ]);
    expect(password.value).toBe("");
    await fireEvent.click(button("Remove example.com"));
    await waitFor(() =>
      expect(sent("vault_delete_secret")).toEqual([{ kind: "archive_password", label: "example.com" }]),
    );
    expect(onChanged).toHaveBeenCalledTimes(2);
  });
});

describe("the dialog that adds downloads", () => {
  const open = (initialText: string, over = {}) => {
    const props = { initialText, onClose: vi.fn(), onAdded: vi.fn(), onProblem: vi.fn(), ...over };
    render(AddUrlDialog, props);
    return props;
  };

  it("asks about extracting only for an archive", async () => {
    open("https://example.com/film.mp4");
    expect(screen.queryByRole("group", { name: "Archive" })).toBeNull();
    cleanup();
    const props = open("https://example.com/photos.zip");
    const choice = within(screen.getByRole("group", { name: "Archive" }));
    expect(choice.queryByLabelText("Password of the archive")).toBeNull();
    await fireEvent.click(choice.getByRole("checkbox"));
    await fireEvent.input(choice.getByLabelText("Password of the archive"), { target: { value: "x" } });
    await fireEvent.click(button("Add download"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("extract_download")).toEqual([{ id: "new", password: "x" }]);
  });

  it("can leave one archive alone when all are extracted", async () => {
    const props = open("https://example.com/photos.zip", { autoExtract: true });
    await fireEvent.click(screen.getByRole("checkbox", { name: "Extract when done" }));
    await fireEvent.click(button("Add download"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("extract_download")).toEqual([{ id: "new", media: { kind: "stop" } }]);
  });

  it("puts the download in a queue, which decides when it starts", async () => {
    const props = open("https://example.com/film.mp4", { queues: [night] });
    await fireEvent.change(screen.getByLabelText("Queue"), { target: { value: "night" } });
    await fireEvent.click(button("Add download"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("add_url")).toMatchObject([{ startPaused: true }]);
    expect(sent("resume_download")).toMatchObject([{ id: "new", queue: "night" }]);
  });

  it("loads the same file from several servers once", async () => {
    const links = "https://a.example.org/linux.iso\nhttps://b.example.net/linux.iso";
    answers.enqueue_metalink = () => [{ id: "new", state: "Queued", duplicateOf: null }];
    const props = open(links);
    expect(button("Add 2 downloads")).toBeTruthy();
    await fireEvent.click(screen.getByRole("checkbox", { name: /same file on several servers/ }));
    await fireEvent.click(button("Add download"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
    expect(sent("add_url")).toEqual([]);
    expect(sent("enqueue_metalink")).toHaveLength(1);
    expect(areMirrors(readInput("https://a.test/1.iso\nhttps://b.test/2.iso"))).toBe(false);
    expect(areMirrors(readInput("https://a.test/1.iso\nhttps://a.test/x/1.iso"))).toBe(false);
  });
});

describe("the list while files are extracted", () => {
  let deck: Deck;
  let notices: Notices;
  const toast = () => notices.toasts.at(-1);

  beforeEach(async () => {
    answers.list_downloads = () => ({ items: [row(), row({ id: "b", ...loading })], nextCursor: null });
    answers.get_stats = () => ({ countsByState: {}, countsByCategory: {}, globalBps: 0, active: 0, queued: 0 });
    const prefs = new Preferences();
    notices = new Notices(prefs);
    deck = new Deck(prefs, notices);
    await deck.refresh();
  });
  afterEach(() => deck.destroy());

  it("shows the work, and asks for a password that is needed", () => {
    const onExtract = vi.spyOn(deck, "onExtract");
    deck.event({ type: "actions_changed", id: "a", status: "running", message: "Extracting" });
    expect(deck.doing.get("a")).toBe("Extracting");
    deck.event({ type: "actions_changed", id: "a", status: "needs_password", message: "A password is needed" });
    expect(deck.doing.has("a")).toBe(false);
    expect(toast()?.action?.label).toBe("Enter password…");
    expect(deck.cache.rows.get("a")?.extract).toBe(true);
    toast()?.action?.run();
    expect(onExtract).toHaveBeenCalledWith(expect.objectContaining({ id: "a" }));
  });

  it("offers to extract a new archive, unless that happens anyway", () => {
    const done = { type: "completed", id: "b", totalBytes: 1000, blake3Hex: "" } as const;
    deck.event(done);
    expect(toast()?.action?.label).toBe("Extract…");
    deck.autoExtract = true;
    deck.event(done);
    expect(toast()?.action).toBeUndefined();
  });

  it("remembers what is extracted later", () => {
    const later = () => deck.willExtract(deck.rowMap.get("b") ?? row());
    expect(later()).toBe(false);
    deck.workStarted(["b"]);
    expect(later()).toBe(true);
  });

  it("puts the work in a few words", () => {
    expect(shortWork("Extracting")).toBe("Extracting…");
    expect(shortWork("Making film.mp3, 45 %")).toBe("Converting 45%");
  });

  it("goes on without the settings when they cannot be read", async () => {
    answers.get_settings = refuse("no daemon");
    vi.spyOn(api, "getPostprocSettings");
    await expect(deck.loadSettings()).resolves.toBeUndefined();
    expect(deck.queues).toEqual([]);
  });
});
