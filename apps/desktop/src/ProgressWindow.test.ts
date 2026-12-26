import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { tick } from "svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ProgressWindow from "./ProgressWindow.svelte";
import type { DownloadRow, ProgressEntry } from "./lib/types";

const { calls, answers, listeners } = vi.hoisted(() => ({
  calls: [] as { cmd: string; args: unknown }[],
  answers: {} as Record<string, unknown>,
  listeners: new Map<string, (e: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: unknown) => {
    calls.push({ cmd, args });
    const answer = answers[cmd];
    if (answer instanceof Error) throw { kind: "daemon", message: answer.message };
    return structuredClone(answer);
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, cb: (e: { payload: unknown }) => void) => {
    listeners.set(name, cb);
    return () => listeners.delete(name);
  },
}));

const MIB = 1_048_576;
const entry = (
  id: string,
  filename: string,
  row: Partial<DownloadRow> = {},
  over: Partial<ProgressEntry> = {},
): ProgressEntry => ({
  row: {
    id,
    filename,
    state: "Running",
    url: `https://files.example.com/${filename}`,
    destDir: "D:\\Downloads",
    totalBytes: 100 * MIB,
    downloadedBytes: 25 * MIB,
    category: "Programs",
    filePresence: row.state === "Completed" ? "Present" : "NotFinalized",
    errorCode: null,
    errorMessage: null,
    createdAt: 0,
    updatedAt: 0,
    completedAt: null,
    pauseReason: null,
    ...row,
  } as DownloadRow,
  acceptRanges: true,
  postprocStatus: null,
  postprocMessage: null,
  segments: [0, 1].map((i) => ({
    segmentId: i,
    startOffset: i * 50 * MIB,
    endOffset: (i + 1) * 50 * MIB - 1,
    verifiedCursor: i * 50 * MIB + 12 * MIB,
    state: "Active",
    speedBps: 1000,
  })) as ProgressEntry["segments"],
  ...over,
});
const done: Partial<DownloadRow> = { state: "Completed", downloadedBytes: 100 * MIB };

function show(items: ProgressEntry[], over: object = {}) {
  answers.get_progress_window = {
    items,
    stats: { countsByState: {}, countsByCategory: {}, globalBps: 0, active: 1, queued: 0 },
    closeWhenDone: false,
    shows: true,
    theme: "dark",
    ...over,
  };
}
async function emit(name: string, payload?: unknown) {
  listeners.get(name)?.({ payload });
  await tick();
}
const sent = (cmd: string) =>
  calls.filter((c) => c.cmd === cmd).map((c) => (c.args as { args?: unknown } | undefined)?.args);
const button = (name: string | RegExp) => screen.findByRole("button", { name });

describe("the window that shows the progress of new downloads", () => {
  beforeEach(() => {
    calls.length = 0;
    listeners.clear();
    localStorage.clear();
    for (const key of Object.keys(answers)) delete answers[key];
    show([entry("a", "film.mp4")]);
  });

  it("shows the state at once and follows the progress without asking again", async () => {
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "film.mp4" });
    expect(screen.getByText("files.example.com")).toBeTruthy();
    const bar = screen.getByRole("progressbar", { name: "Progress" });
    expect(bar.getAttribute("aria-valuenow")).toBe("25");
    const asked = calls.filter((c) => c.cmd === "get_progress_window").length;

    await emit("progress", {
      globalBps: 5_000_000,
      items: [
        { id: "a", downloadedBytes: 60 * MIB, totalBytes: 100 * MIB, speedBps: 5_000_000, etaSecs: 9, activeWorkers: 2 },
        { id: "other", downloadedBytes: 1, totalBytes: 2, speedBps: 1, etaSecs: 1, activeWorkers: 1 },
      ],
    });
    expect(bar.getAttribute("aria-valuenow")).toBe("60");
    expect(screen.getByText("60%")).toBeTruthy();
    expect(screen.getByText("5.0 MB/s · 9s left")).toBeTruthy();
    expect(await button("2 connections")).toBeTruthy();
    expect(calls.filter((c) => c.cmd === "get_progress_window")).toHaveLength(asked);
  });

  it("keeps the speed when the list is read again", async () => {
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "film.mp4" });
    await emit("progress", {
      globalBps: 5_000_000,
      items: [{ id: "a", downloadedBytes: 60 * MIB, totalBytes: 100 * MIB, speedBps: 5_000_000, etaSecs: 9, activeWorkers: 2 }],
    });
    show([entry("b", "song.mp3"), entry("a", "film.mp4", { downloadedBytes: 61 * MIB })]);
    await emit("progress-window-changed");
    await screen.findByRole("heading", { name: "song.mp3" });
    await fireEvent.click(await button(/film\.mp4/));
    expect(screen.getByText("5.0 MB/s · 9s left")).toBeTruthy();
  });

  it("opens the newest one, and the one that the user chooses", async () => {
    show([entry("b", "song.mp3"), entry("a", "film.mp4"), entry("c", "old.zip", done)]);
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "song.mp3" });
    await waitFor(() => expect(calls.filter((c) => c.cmd === "set_inspected_download").at(-1)?.args).toEqual({ args: { id: "b" } }));
    await fireEvent.click(await button(/film\.mp4/));
    expect(screen.getByRole("heading", { name: "film.mp4" })).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "song.mp3" })).toBeNull();
    await waitFor(() => expect(calls.filter((c) => c.cmd === "set_inspected_download").at(-1)?.args).toEqual({ args: { id: "a" } }));
  });

  it("goes on to the next one when the open one is complete", async () => {
    show([entry("b", "song.mp3"), entry("a", "film.mp4")]);
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "song.mp3" });
    show([entry("b", "song.mp3", done), entry("a", "film.mp4")]);
    await emit("download-event", { type: "completed", id: "b" });
    await screen.findByRole("heading", { name: "film.mp4" });
  });

  it("tells the task bar what loads now, or else what needs the user", async () => {
    const last = () => sent("arrange_progress_window").at(-1);
    const now = async (items: ProgressEntry[], expected: object) => {
      show(items);
      await emit("progress-window-changed");
      await waitFor(() => expect(last()).toMatchObject(expected));
    };
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(100);
    render(ProgressWindow);
    const paused = entry("b", "song.mp3", { state: "Paused" });
    const failed = entry("c", "tool.exe", { state: "Failed" });
    await now([entry("a", "film.mp4"), paused], { title: "25% of film.mp4", percent: 25, standing: "running" });
    await now([entry("a", "film.mp4"), entry("d", "x.iso", { downloadedBytes: 75 * MIB })], { title: "50% of 2 downloads", percent: 50 });
    await now([entry("a", "film.mp4", { totalBytes: null })], { title: "Downloading film.mp4", standing: "running" });
    await now([failed, paused], { title: "Stopped: tool.exe", standing: "failed" });
    await now([paused, entry("a", "film.mp4", done)], { title: "Paused: song.mp3", standing: "paused" });
    await now([entry("a", "film.mp4", done)], { title: "Complete: film.mp4", standing: "done", height: 252 });
  });

  it("pauses, and cancels together with the part that was loaded", async () => {
    render(ProgressWindow);
    await fireEvent.click(await button("Pause"));
    expect(sent("pause_download")).toHaveLength(1);
    await waitFor(async () => expect((await button("Cancel download")).hasAttribute("disabled")).toBe(false));
    await fireEvent.click(await button("Cancel download"));
    expect(sent("cancel_download")).toEqual([{ id: "a", deletePartial: true }]);
    // The window does not wait for an answer about it: the list says what is left.
    expect(sent("dismiss_progress")).toEqual([]);
  });

  it("says before the pause that this server cannot continue", async () => {
    show([entry("a", "film.mp4", {}, { acceptRanges: false })]);
    render(ProgressWindow);
    expect(await screen.findByText("Starts again from 0 after a pause")).toBeTruthy();
  });

  it("does not show a bar for a size that nobody knows", async () => {
    show([entry("a", "film.mp4", { totalBytes: null })]);
    render(ProgressWindow);
    expect(await screen.findByText("25.0 MiB, size not known")).toBeTruthy();
    expect(screen.queryByRole("progressbar")).toBeNull();
  });

  it("opens a complete file and is done with it", async () => {
    show([entry("a", "film.mp4", done)]);
    render(ProgressWindow);
    await fireEvent.click(await button("Open"));
    await waitFor(() => expect(sent("dismiss_progress")).toEqual([{ id: "a" }]));
    expect(sent("open_file")).toHaveLength(1);
  });

  it("stays and says why when the file cannot be opened", async () => {
    show([entry("a", "film.mp4", done)]);
    answers.open_file = new Error("The file is not there any more.");
    render(ProgressWindow);
    await fireEvent.click(await button("Open"));
    expect((await screen.findByRole("alert")).textContent).toBe("The file is not there any more.");
    expect(sent("dismiss_progress")).toEqual([]);
  });

  it("closes by itself only when the user wants that, and only after the last one", async () => {
    show([entry("b", "song.mp3"), entry("a", "film.mp4")], { closeWhenDone: true });
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "song.mp3" });
    show([entry("b", "song.mp3", done), entry("a", "film.mp4")], { closeWhenDone: true });
    await emit("download-event", { type: "completed", id: "b" });
    await screen.findByRole("heading", { name: "film.mp4" });
    expect(sent("dismiss_progress")).toEqual([]);
    show([entry("b", "song.mp3", done), entry("a", "film.mp4", done)], { closeWhenDone: true });
    await emit("download-event", { type: "completed", id: "a" });
    await waitFor(() => expect(sent("dismiss_progress")).toEqual([{ id: null }]));
  });

  it("stays when the user switches that on for files that are complete already", async () => {
    show([entry("a", "film.mp4", done)]);
    render(ProgressWindow);
    await fireEvent.click(await screen.findByRole("switch", { name: "Close when done" }));
    await waitFor(() => expect(sent("set_progress_options")).toEqual([{ closeWhenDone: true }]));
    expect(sent("dismiss_progress")).toEqual([]);
  });

  it("can be switched off, with a way back", async () => {
    render(ProgressWindow);
    await fireEvent.click(await button("Do not show again"));
    expect(await screen.findByText(/no longer opens by itself/)).toBeTruthy();
    await fireEvent.click(await button("Undo"));
    await button("Do not show again");
    expect(sent("set_progress_options")).toEqual([{ show: false }, { show: true }]);
    // The download that is there now is still shown.
    expect(screen.getByRole("heading", { name: "film.mp4" })).toBeTruthy();
  });

  it("closes with Escape, but only its menu when that is open", async () => {
    render(ProgressWindow);
    await fireEvent.click(await button(/^Speed /));
    const menu = await screen.findByRole("menu", { name: "Speed limit" });
    await fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(sent("dismiss_progress")).toEqual([]);
    await fireEvent.keyDown(document.body, { key: "Escape" });
    expect(sent("dismiss_progress")).toEqual([{ id: null }]);
  });

  it("sets a speed limit from its own deck", async () => {
    render(ProgressWindow);
    await fireEvent.click(await button(/^Speed /));
    await fireEvent.click(await screen.findByRole("menuitemradio", { name: "5.0 MB/s" }));
    expect(sent("set_speed_limit")).toEqual([{ maxBps: 5_000_000 }]);
  });

  it("says what is done with a complete file, and is not done before that", async () => {
    show([entry("a", "photos.zip")], { closeWhenDone: true });
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "photos.zip" });
    await emit("download-event", { type: "actions_changed", id: "a", status: "running", message: "Extracting" });
    show([entry("a", "photos.zip", done, { postprocStatus: "running" })], { closeWhenDone: true });
    await emit("download-event", { type: "completed", id: "a" });
    await waitFor(() => expect(calls.filter((c) => c.cmd === "get_progress_window").length).toBeGreaterThan(1));
    expect(sent("dismiss_progress")).toEqual([]);
    show([entry("a", "photos.zip", done, { postprocStatus: "ok" })], { closeWhenDone: true });
    await emit("download-event", { type: "actions_changed", id: "a", status: "ok" });
    await waitFor(() => expect(sent("dismiss_progress")).toEqual([{ id: null }]));
  });

  it("counts a file as done only after the work that the daemon has announced without a word", async () => {
    show([entry("a", "photos.zip")], { closeWhenDone: true });
    render(ProgressWindow);
    await screen.findByRole("heading", { name: "photos.zip" });
    show([entry("a", "photos.zip", done, { postprocStatus: "running" })], { closeWhenDone: true });
    await emit("download-event", { type: "completed", id: "a" });
    expect(await screen.findByText("Checking…")).toBeTruthy();
    expect(sent("dismiss_progress")).toEqual([]);
    const text = "This archive needs a password";
    show(
      [entry("a", "photos.zip", done, { postprocStatus: "needs_password", postprocMessage: text })],
      { closeWhenDone: true },
    );
    await emit("download-event", { type: "actions_changed", id: "a", status: "needs_password" });
    // The user has to see this, so the window stays.
    expect(await screen.findByText(text)).toBeTruthy();
    expect(sent("dismiss_progress")).toEqual([]);
  });

  it("remembers that the user wants to see the connections", async () => {
    const { unmount } = render(ProgressWindow);
    await fireEvent.click(await button("Details"));
    expect(screen.getByRole("region", { name: "Connections" })).toBeTruthy();
    unmount();
    render(ProgressWindow);
    expect(await screen.findByRole("region", { name: "Connections" })).toBeTruthy();
  });
});
