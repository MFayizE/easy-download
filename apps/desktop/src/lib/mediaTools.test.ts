import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SidecarStatusDto } from "./types";

// The real `api` over a recorded `invoke`, so that every command the UI sends is seen.
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import MediaTools from "./components/settings/MediaTools.svelte";
import { HELPER_GROUPS, Helpers } from "./helpers.svelte";
import { api } from "./ipc";
import { Preferences } from "./preferences.svelte";

const row = (name: string, over: Partial<SidecarStatusDto> = {}): SidecarStatusDto => ({
  name,
  installed: false,
  license_disclosure: `${name} disclosure`,
  managed_install: name !== "node",
  below_minimum: false,
  ...over,
});

let rows: SidecarStatusDto[] = [];
let helpers: Helpers;
let prefs: Preferences;
const open = () => render(MediaTools, { helpers });
const sent = () => invoke.mock.calls.map(([command]) => command as string);

beforeEach(() => {
  rows = [row("yt-dlp"), row("deno"), row("node"), row("ffmpeg")];
  prefs = new Preferences();
  helpers = new Helpers(prefs);
  invoke.mockReset();
  invoke.mockImplementation(async (command: string, payload?: { args?: { name?: string; version?: string } }) => {
    const name = payload?.args?.name ?? "";
    if (command === "list_sidecars") return rows;
    if (command === "check_sidecar_update")
      return { installed: "2.9.9", latest: "2.9.10", minimum: "2.8.1", update_available: true, download_bytes: 44_000_000 };
    if (command === "install_sidecar") {
      rows = rows.map((r) => (r.name === name ? { ...r, installed: true, version: payload?.args?.version ?? "1" } : r));
      return rows.find((r) => r.name === name);
    }
    if (command === "rollback_sidecar") return row(name, { installed: true, version: "2.9.9" });
    if (command === "update_ui_preferences") return null;
    if (command === "add_url") return { id: "x", state: "Queued" };
    throw new Error(`unexpected command ${command}`);
  });
});

afterEach(cleanup);

async function openSetup(): Promise<HTMLElement> {
  open();
  await fireEvent.click(await screen.findByRole("button", { name: "Set up…" }));
  return await screen.findByRole("dialog");
}

const installs = () => invoke.mock.calls.filter(([c]) => c === "install_sidecar").map(([, p]) => p.args);

describe("first use of the helpers", () => {
  it("names the programs, publishers, licenses and sizes", async () => {
    const text = (await openSetup()).textContent ?? "";
    for (const part of [
      "yt-dlp project", "Unlicense", "GPLv3+", "25–40 MB",
      "Deno Land Inc.", "MIT", "40–45 MB",
      "FFmpeg project", "BtbN", "LGPLv2.1+", "83 MB",
    ]) {
      expect(text).toContain(part);
    }
  });

  it("asks the same as the installer", async () => {
    // @ts-expect-error The types of Node are not part of the interface.
    const { readFileSync } = await import("node:fs");
    const hooks: string = readFileSync("src-tauri/windows/installer-hooks.nsh", "utf8");
    for (const group of HELPER_GROUPS) {
      expect(hooks).toContain(`"${group.title} (about ${group.megabytes} MB)"`);
      expect(hooks).toContain(group.names.join(" "));
      expect(hooks).toContain(group.text);
    }
  });

  it("sends nothing before acceptance", async () => {
    open();
    const setup = await screen.findByRole("button", { name: "Set up…" });
    // Reading the local list is the only command of the page itself.
    expect(sent()).toEqual(["list_sidecars"]);
    invoke.mockClear();
    await fireEvent.click(setup);
    await screen.findByRole("dialog");
    await new Promise((r) => setTimeout(r, 50));
    expect(sent()).toEqual([]);
  });

  it.each(["button", "Escape"])("declining with %s sends nothing and leaves downloads working", async (how) => {
    const dialog = await openSetup();
    invoke.mockClear();
    if (how === "button") await fireEvent.click(within(dialog).getByRole("button", { name: "Not now" }));
    else await fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(sent()).toEqual([]);
    expect(screen.getByText(/built-in engine and need no extra tools/)).toBeTruthy();

    // The path of every other download does not depend on the tools.
    await api.addUrl({ url: "https://cdn.example/master.m3u8" });
    expect(sent()).toEqual(["add_url"]);
  });

  it("installs all after acceptance, without naming a version", async () => {
    const dialog = await openSetup();
    await fireEvent.click(within(dialog).getByRole("button", { name: "Accept and download, about 153 MB" }));
    expect(await screen.findByText("Installed and verified yt-dlp, Deno and FFmpeg.")).toBeTruthy();
    expect(installs()).toEqual([
      { name: "yt-dlp", variant: "upstream", licenseAccepted: true },
      { name: "deno", variant: "upstream", licenseAccepted: true },
      { name: "ffmpeg", variant: "lgpl", licenseAccepted: true },
    ]);
    expect(helpers.missing).toEqual([]);
    expect(prefs.helpersWanted).toEqual([]);
  });

  it("loads only what is ticked", async () => {
    const dialog = await openSetup();
    const video = within(dialog).getByRole("checkbox", { name: /YouTube/ });
    const ffmpeg = within(dialog).getByRole("checkbox", { name: /MP3/ });
    await fireEvent.click(video);
    await fireEvent.click(ffmpeg);
    expect(within(dialog).getByRole("button", { name: /Accept/ }).hasAttribute("disabled")).toBe(true);
    await fireEvent.click(ffmpeg);
    await fireEvent.click(within(dialog).getByRole("button", { name: "Accept and download, about 83 MB" }));
    expect(await screen.findByText("Installed and verified FFmpeg.")).toBeTruthy();
    expect(installs().map((args) => args.name)).toEqual(["ffmpeg"]);
  });

  it("does not ask for Deno when an approved Node is used, nor for an FFmpeg it cannot load", async () => {
    rows = [
      row("yt-dlp", { installed: true }),
      row("deno"),
      row("node", { installed: true }),
      row("ffmpeg", { managed_install: false }),
    ];
    open();
    await waitFor(() => expect(helpers.parts.map((p) => [p.label, p.ready])).toEqual([
      ["yt-dlp", true], ["Node", true], ["FFmpeg", false],
    ]));
    expect(screen.queryByRole("button", { name: "Set up…" })).toBeNull();
  });
});

describe("what the user agreed to before", () => {
  it("is loaded without another question, and what fails is kept for the next start", async () => {
    prefs.helpersWanted = ["yt-dlp", "ffmpeg"];
    const answer = invoke.getMockImplementation();
    invoke.mockImplementation(async (command: string, payload?: { args?: { name?: string } }) => {
      if (command === "install_sidecar" && payload?.args?.name === "yt-dlp") throw { message: "No connection." };
      return answer?.(command, payload);
    });
    await expect(helpers.finish()).rejects.toEqual({
      message: "Could not set up yt-dlp. No connection. Downdeck tries again when it starts.",
    });
    expect(prefs.helpersWanted).toEqual(["yt-dlp"]);
    invoke.mockImplementation(answer!);
    expect(await helpers.finish()).toBe("Installed and verified yt-dlp.");
    expect(prefs.helpersWanted).toEqual([]);
    expect(await helpers.finish()).toBe("");
  });

  it("is not loaded twice when the daemon is at it already", async () => {
    vi.useFakeTimers();
    try {
      prefs.helpersWanted = ["deno"];
      rows = [row("deno", { installing: { done_bytes: 11, total_bytes: 44 } })];
      const work = helpers.finish();
      expect(helpers.finish()).toBe(work);
      await vi.advanceTimersByTimeAsync(2500);
      expect(helpers.loading).toEqual({ label: "Deno", percent: 25 });
      rows = [row("deno", { installed: true })];
      await vi.advanceTimersByTimeAsync(2500);
      expect(await work).toBe("Installed and verified Deno.");
      expect(installs()).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("updates and rollback", () => {
  it("keeps checking and installing apart", async () => {
    rows = [row("deno", { installed: true, version: "2.9.9" })];
    open();
    await fireEvent.click(await screen.findByRole("button", { name: "Check for update" }));
    const install = await screen.findByRole("button", { name: "Install update 2.9.10 (44 MB)" });
    expect(sent()).not.toContain("install_sidecar");
    await waitFor(() => expect(install.hasAttribute("disabled")).toBe(false));
    await fireEvent.click(install);
    expect(await screen.findByText("Updated deno to 2.9.10.")).toBeTruthy();
    expect(invoke).toHaveBeenCalledWith("install_sidecar", {
      args: { name: "deno", variant: "upstream", licenseAccepted: true, version: "2.9.10" },
    });
  });

  it("rolls back only when a previous version exists, and shows refusals", async () => {
    rows = [
      row("yt-dlp", { installed: true, version: "2026.12.12" }),
      row("deno", { installed: true, version: "2.9.10", previous_version: "2.9.9" }),
    ];
    open();
    const buttons = await screen.findAllByRole("button", { name: /Roll back/ });
    expect(buttons.map((b) => b.textContent?.trim())).toEqual(["Roll back to 2.9.9"]);
    await fireEvent.click(buttons[0] as HTMLElement);
    expect(await screen.findByText("deno is back on 2.9.9.")).toBeTruthy();

    const answer = invoke.getMockImplementation();
    invoke.mockImplementation(async (command: string, payload?: unknown) => {
      if (command === "rollback_sidecar") throw { message: "too old" };
      return answer?.(command, payload);
    });
    const again = await screen.findByRole("button", { name: /Roll back/ });
    await waitFor(() => expect(again.hasAttribute("disabled")).toBe(false));
    await fireEvent.click(again);
    expect((await screen.findByRole("alert")).textContent).toBe("too old");
  });

  it("offers neither for a tool the app does not install", async () => {
    rows = [row("ffmpeg", { installed: true, managed_install: false }), row("node", { installed: true })];
    open();
    await screen.findAllByRole("button", { name: "Remove" });
    expect(screen.queryByRole("button", { name: /update|Roll back/ })).toBeNull();
  });
});
