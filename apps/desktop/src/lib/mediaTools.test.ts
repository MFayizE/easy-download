import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SidecarStatusDto } from "./types";

// The real `api` over a recorded `invoke`, so that every command the UI sends is seen.
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import MediaTools from "./components/settings/MediaTools.svelte";
import { api } from "./ipc";

const row = (name: string, over: Partial<SidecarStatusDto> = {}): SidecarStatusDto => ({
  name,
  installed: false,
  license_disclosure: `${name} disclosure`,
  managed_install: name === "yt-dlp" || name === "deno",
  below_minimum: false,
  ...over,
});

let rows: SidecarStatusDto[] = [];
const sent = () => invoke.mock.calls.map(([command]) => command as string);

beforeEach(() => {
  rows = [row("yt-dlp"), row("deno"), row("node"), row("ffmpeg")];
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
    if (command === "add_url") return { id: "x", state: "Queued" };
    throw new Error(`unexpected command ${command}`);
  });
});

afterEach(cleanup);

async function openSetup(): Promise<HTMLElement> {
  render(MediaTools);
  await fireEvent.click(await screen.findByRole("button", { name: "Set up…" }));
  return await screen.findByRole("dialog");
}

describe("first use of the media tools", () => {
  it("names both tools, publishers, licenses and sizes", async () => {
    const text = (await openSetup()).textContent ?? "";
    for (const part of ["yt-dlp", "Deno", "yt-dlp project", "Deno Land Inc.", "Unlicense", "MIT", "25–40 MB", "40–45 MB"]) {
      expect(text).toContain(part);
    }
  });

  it("sends nothing before acceptance", async () => {
    render(MediaTools);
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

  it("installs both after acceptance, yt-dlp at its latest and Deno at the pinned version", async () => {
    const dialog = await openSetup();
    invoke.mockClear();
    await fireEvent.click(within(dialog).getByRole("button", { name: "Accept and download" }));
    expect(await screen.findByText("Installed and verified yt-dlp and deno.")).toBeTruthy();
    const installs = invoke.mock.calls.filter(([c]) => c === "install_sidecar").map(([, p]) => p);
    expect(installs).toEqual([
      { args: { name: "yt-dlp", variant: "upstream", licenseAccepted: true } },
      { args: { name: "deno", variant: "upstream", licenseAccepted: true } },
    ]);
    expect(screen.getByText("Ready")).toBeTruthy();
  });

  it("does not ask for Deno when an approved Node is used", async () => {
    rows = [row("yt-dlp", { installed: true }), row("deno"), row("node", { installed: true })];
    render(MediaTools);
    expect(await screen.findByText("Ready")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Set up…" })).toBeNull();
  });
});

describe("updates and rollback", () => {
  it("keeps checking and installing apart", async () => {
    rows = [row("deno", { installed: true, version: "2.9.9" })];
    render(MediaTools);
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
    render(MediaTools);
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
    rows = [row("ffmpeg", { installed: true }), row("node", { installed: true })];
    render(MediaTools);
    await screen.findAllByRole("button", { name: "Remove" });
    expect(screen.queryByRole("button", { name: /update|Roll back/ })).toBeNull();
  });
});
