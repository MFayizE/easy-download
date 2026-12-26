import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import AddUrlDialog from "./components/dialogs/AddUrlDialog.svelte";
import type { StreamInspectView } from "./types";

const WATCH = "https://www.youtube.com/watch?v=abc";
const added = { id: "1", state: "Running", duplicateOf: null };
const found: StreamInspectView = {
  supported: true,
  reason: null,
  drmProtected: false,
  kind: null,
  variants: [
    { id: 0, width: null, height: null, bandwidth: null, codecs: null, supported: true, format: "bv+ba", label: "1080p · MP4", bytes: 1_048_576 },
    { id: 1, width: null, height: null, bandwidth: null, codecs: null, supported: true, format: "ba", label: "Sound only · M4A" },
  ],
  audio: [],
  durationMs: 61_000,
  estimatedBytes: null,
  title: "A talk",
};

let inspected: () => unknown;
const sent = (command: string) =>
  invokeMock.mock.calls.filter(([name]) => name === command).map(([, payload]) => payload.args);
const open = (initialText: string, more: object = {}) => {
  const props = { onClose: vi.fn(), onAdded: vi.fn(), onGetHelper: vi.fn(), ...more };
  render(AddUrlDialog, { initialText, ...props });
  return props;
};
const submit = (name = "Add download") => fireEvent.click(screen.getByRole("button", { name }));
const ofPage = () => screen.findByRole<HTMLInputElement>("checkbox", { name: "Load the video of this page" });

beforeEach(() => {
  inspected = () => found;
  const answers: Record<string, () => unknown> = {
    get_recent_folders: () => [],
    search_history: () => ({ items: [], nextCursor: null }),
    inspect_stream: () => inspected(),
    enqueue_stream: () => added,
    add_url: () => added,
  };
  invokeMock.mockImplementation(async (command: string) => answers[command]?.());
});
afterEach(() => {
  cleanup();
  invokeMock.mockReset();
});

describe("a link to a page with a video", () => {
  it("shows the qualities by itself and loads the chosen one", async () => {
    const { onAdded } = open(WATCH);
    const quality = await screen.findByLabelText<HTMLSelectElement>("Quality", {}, { timeout: 3000 });
    expect(sent("inspect_stream")).toEqual([{ url: WATCH, headers: [], page: true }]);
    expect([...quality.options].map((o) => o.text)).toEqual(["1080p · MP4 · 1.0 MiB", "Sound only · M4A"]);
    screen.getByText("A talk · 1 min");
    expect(screen.queryByLabelText(/File name/)).toBeNull();
    await fireEvent.change(quality, { target: { value: quality.options[1]!.value } });
    await submit();
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    const page = { format: "ba", title: "A talk", all: false };
    expect(sent("enqueue_stream")).toEqual([{ url: WATCH, startPaused: false, page }]);
    expect(sent("add_url")).toEqual([]);
  });

  it("can be added before the qualities are there, also with its whole list", async () => {
    inspected = () => new Promise(() => {});
    const { onAdded } = open(`${WATCH}&list=xyz`);
    await fireEvent.click(await screen.findByRole("checkbox", { name: "Load all videos of this list" }));
    await submit();
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(sent("enqueue_stream")[0].page).toEqual({ all: true });
  });

  it("can be the page itself, and another page can have a video", async () => {
    open(WATCH);
    await fireEvent.click(await ofPage());
    await submit();
    await waitFor(() => expect(sent("add_url")).toHaveLength(1));
    cleanup();

    open("https://talks.example/42");
    const box = await ofPage();
    expect(box.checked).toBe(false);
    await fireEvent.click(box);
    await screen.findByLabelText("Quality", {}, { timeout: 3000 });
    expect(sent("inspect_stream").at(-1).url).toBe("https://talks.example/42");
  });

  it("is not added when there is nothing to load", async () => {
    inspected = () => ({ ...found, supported: false, reason: "There is no video on this page.", variants: [] });
    open(WATCH);
    await screen.findByText("There is no video on this page.", {}, { timeout: 3000 });
    const button = screen.getByRole<HTMLButtonElement>("button", { name: "Add download" });
    expect(button.disabled).toBe(true);
    // The page itself can be loaded.
    await fireEvent.click(await ofPage());
    expect(button.disabled).toBe(false);
  });

  it("asks for the helper first when it is missing", async () => {
    const { onGetHelper } = open(WATCH, { hasVideoHelper: false });
    await submit();
    expect((await screen.findByRole("alert")).textContent).toMatch(/helper/);
    expect(sent("enqueue_stream")).toEqual([]);
    await fireEvent.click(screen.getByRole("button", { name: "Set it up…" }));
    expect(onGetHelper).toHaveBeenCalled();
  });

  it("is told apart from the other links of a list", async () => {
    const { onAdded } = open(`${WATCH}\nhttps://a.example/file.zip`);
    await submit("Add 2 downloads");
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(sent("enqueue_stream").map(({ url, page }) => [url, page])).toEqual([[WATCH, {}]]);
    expect(sent("add_url").map(({ url }) => url)).toEqual(["https://a.example/file.zip"]);
  });
});
