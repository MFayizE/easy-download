import { fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import SavePrompt from "./SavePrompt.svelte";

const { calls, answers, listeners } = vi.hoisted(() => ({
  calls: [] as { cmd: string; args: unknown }[],
  answers: {} as Record<string, unknown>,
  listeners: new Map<string, (e: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args: unknown) => {
    calls.push({ cmd, args });
    const answer = answers[cmd];
    if (answer instanceof Error) throw { kind: "validation", message: answer.message };
    return structuredClone(answer);
  },
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, cb: (e: { payload: unknown }) => void) => {
    listeners.set(name, cb);
    return () => listeners.delete(name);
  },
}));

const film = {
  id: "a",
  filename: "film.mp4",
  site: "videos.example.com",
  folder: "D:\\Downloads",
  state: "Running",
  downloadedBytes: 1_048_576,
  totalBytes: 4_194_304,
};
const sent = (cmd: string) => calls.filter((c) => c.cmd === cmd).map((c) => c.args);

describe("the window that asks where to save", () => {
  beforeEach(() => {
    calls.length = 0;
    listeners.clear();
    for (const key of Object.keys(answers)) delete answers[key];
    answers.get_save_prompt = {
      items: [film],
      recentFolders: ["D:\\Downloads", "D:\\Films"],
      theme: "dark",
    };
    answers.pick_save_folder = { path: "E:\\Archive" };
  });

  it("saves with a new name in a recent folder, and sends no path", async () => {
    render(SavePrompt);
    const name = await screen.findByRole("textbox", { name: "File name" });
    expect(screen.getByText("From videos.example.com")).toBeTruthy();
    expect(screen.getByText("4.0 MiB, 25% loaded")).toBeTruthy();
    await waitFor(() =>
      expect(document.activeElement).toBe(screen.getByRole("button", { name: "Save" })),
    );
    await fireEvent.input(name, { target: { value: "holiday.mp4" } });
    await fireEvent.click(screen.getByRole("button", { name: "D:\\Films" }));
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(sent("finish_save_prompt")).toEqual([
      {
        args: {
          items: [{ id: "a", filename: "holiday.mp4" }],
          folder: { recent: 1 },
          stopAsking: false,
        },
      },
    ]);
  });

  it("asks about extracting only for an archive, and sends the password", async () => {
    render(SavePrompt);
    const name = await screen.findByRole("textbox", { name: "File name" });
    expect(screen.queryByRole("checkbox", { name: "Extract when done" })).toBeNull();
    // The new name counts.
    await fireEvent.input(name, { target: { value: "film.zip" } });
    await fireEvent.click(screen.getByRole("checkbox", { name: "Extract when done" }));
    const password = screen.getByLabelText<HTMLInputElement>("Password of the archive");
    expect(password.type).toBe("password");
    await fireEvent.input(password, { target: { value: "open-sesame" } });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(sent("finish_save_prompt")).toMatchObject([
      { args: { items: [{ id: "a", filename: "film.zip", extract: true, password: "open-sesame" }] } },
    ]);
  });

  it("starts with what the settings say, and tells only a difference", async () => {
    answers.get_save_prompt = {
      items: [{ ...film, filename: "photos.zip" }],
      recentFolders: [],
      theme: "dark",
      autoExtract: true,
    };
    render(SavePrompt);
    const extract = await screen.findByRole<HTMLInputElement>("checkbox", { name: "Extract when done" });
    expect(extract.checked).toBe(true);
    await fireEvent.click(extract);
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(sent("finish_save_prompt")).toMatchObject([
      { args: { items: [{ id: "a", filename: "photos.zip", extract: false }] } },
    ]);
  });

  it("uses the folder that was picked, and can stop asking", async () => {
    render(SavePrompt);
    await screen.findByRole("textbox", { name: "File name" });
    await fireEvent.click(screen.getByRole("button", { name: "Browse…" }));
    expect(await screen.findByText("E:\\Archive")).toBeTruthy();
    await fireEvent.click(screen.getByRole("checkbox"));
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(sent("finish_save_prompt")).toMatchObject([
      { args: { folder: "picked", stopAsking: true } },
    ]);
  });

  it("keeps what was typed while the download goes on and another one comes", async () => {
    render(SavePrompt);
    const name = await screen.findByRole("textbox", { name: "File name" });
    await fireEvent.input(name, { target: { value: "holiday.mp4" } });
    await waitFor(() => expect(listeners.has("progress")).toBe(true));
    listeners.get("progress")?.({ payload: { items: [{ id: "a", downloadedBytes: 2_097_152 }] } });
    expect(await screen.findByText("4.0 MiB, 50% loaded")).toBeTruthy();

    answers.get_save_prompt = {
      items: [
        { ...film, state: "Completed" },
        { ...film, id: "b", filename: "b.zip", folder: "D:\\Archives" },
      ],
      recentFolders: [],
      theme: "dark",
    };
    listeners.get("save-prompt-changed")?.({ payload: null });
    await waitFor(() => expect(screen.getAllByRole("textbox")).toHaveLength(2));
    const names = screen.getAllByRole<HTMLInputElement>("textbox").map((i) => i.value);
    expect(names).toEqual(["holiday.mp4", "b.zip"]);
    expect(screen.getByText("4.0 MiB, already here")).toBeTruthy();
    expect(screen.getByText("Each file in its own folder")).toBeTruthy();
  });

  it("asks about a video before anything of it is there", async () => {
    answers.get_save_prompt = {
      items: [{ ...film, filename: "The film", downloadedBytes: 0, totalBytes: null }],
      recentFolders: [],
      theme: "dark",
    };
    render(SavePrompt);
    expect(await screen.findByDisplayValue("The film")).toBeTruthy();
    expect(screen.getByText("Starting…")).toBeTruthy();
    await waitFor(() => expect(listeners.has("progress")).toBe(true));
    const now = { id: "a", downloadedBytes: 1_048_576, totalBytes: 4_194_304 };
    listeners.get("progress")?.({ payload: { items: [now] } });
    expect(await screen.findByText("4.0 MiB, 25% loaded")).toBeTruthy();
  });

  it("changes nothing on Escape, and shows why a file was not saved", async () => {
    render(SavePrompt);
    const name = await screen.findByRole("textbox", { name: "File name" });
    await fireEvent.input(name, { target: { value: "a/b" } });
    answers.finish_save_prompt = new Error("This file name cannot be used.");
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect((await screen.findByRole("alert")).textContent).toBe("This file name cannot be used.");
    await fireEvent.keyDown(window, { key: "Escape" });
    expect(sent("finish_save_prompt")[1]).toEqual({
      args: { items: [{ id: "a", filename: "film.mp4" }], folder: null, stopAsking: false },
    });
  });

  it("cancels a download, and names it when a finished file would be deleted", async () => {
    const { unmount } = render(SavePrompt);
    await screen.findByRole("textbox", { name: "File name" });
    await fireEvent.click(screen.getByRole("button", { name: "Cancel download" }));
    expect(sent("discard_save_prompt")).toHaveLength(1);
    unmount();
    answers.get_save_prompt = {
      items: [{ ...film, state: "Completed" }],
      recentFolders: [],
      theme: "dark",
    };
    render(SavePrompt);
    expect(await screen.findByRole("button", { name: "Delete file" })).toBeTruthy();
  });
});
