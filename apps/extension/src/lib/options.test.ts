// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings, MAX_MIN_SIZE_BYTES, sanitizeSettings, SETTINGS_STORAGE_KEY } from "./settings";
import { joinSize, splitSize } from "./size";
import type { ExtensionSettings } from "./types";

const { sendMessage, storageGet, getAll, onChanged } = vi.hoisted(() => ({
  onChanged: { addListener: vi.fn(), removeListener: vi.fn() },
  sendMessage: vi.fn(),
  storageGet: vi.fn(),
  getAll: vi.fn(),
}));

vi.mock("wxt/browser", () => ({
  browser: {
    runtime: { sendMessage },
    storage: { local: { get: storageGet }, onChanged },
    permissions: { request: vi.fn(async () => true), contains: vi.fn(async () => true) },
    commands: { getAll },
  },
}));

import OptionsApp from "../../entrypoints/options/App.svelte";

let stored: ExtensionSettings;
let snapshot: Record<string, unknown>;
const saved = () =>
  sendMessage.mock.calls.map(([m]) => m as { type: string; settings: ExtensionSettings }).filter((m) => m.type === "save_settings");

beforeEach(() => {
  stored = defaultSettings();
  snapshot = { connection: "connected", daemonVersion: "0.1.0" };
  storageGet.mockReset().mockImplementation(async () => ({ [SETTINGS_STORAGE_KEY]: stored }));
  sendMessage.mockReset().mockImplementation(async (m: { type: string }) => (m.type === "get_snapshot" ? snapshot : undefined));
  getAll.mockReset().mockResolvedValue([{ name: "open-stream-picker", shortcut: "Alt+Shift+V" }]);
});
afterEach(cleanup);

const size = () => screen.findByLabelText("Smallest file") as Promise<HTMLInputElement>;
const unit = () => screen.getByLabelText("Unit of the smallest file") as HTMLSelectElement;
const save = () => fireEvent.click(screen.getByRole("button", { name: "Save" }));

describe("options page (M8.3)", () => {
  it("shows the connection, and what to do without one", async () => {
    render(OptionsApp);
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
    cleanup();
    snapshot = { connection: "host_missing" };
    const { container } = render(OptionsApp);
    expect(await screen.findByText("Open Downdeck to finish setup.")).toBeTruthy();
    expect(container.textContent).not.toContain("native-host");
  });

  it("shows the shortcut that the browser has, not only the suggested one", async () => {
    render(OptionsApp);
    expect((await screen.findByText("Alt+Shift+V")).tagName).toBe("KBD");
    cleanup();
    getAll.mockResolvedValue([{ name: "open-stream-picker", shortcut: "" }]);
    render(OptionsApp);
    expect(await screen.findByText(/No shortcut is set/)).toBeTruthy();
  });

  it("edits the threshold in KB or MB and stores bytes", async () => {
    render(OptionsApp);
    const field = await size();
    await waitFor(() => expect(field.value).toBe("1"));
    expect(unit().value).toBe("MB");
    await fireEvent.input(field, { target: { value: "2.5" } });
    await save();
    expect(saved().at(-1)!.settings.minSizeBytes).toBe(2_621_440);
    await fireEvent.input(field, { target: { value: "500" } });
    await fireEvent.change(unit(), { target: { value: "KB" } });
    await save();
    expect(saved().at(-1)!.settings.minSizeBytes).toBe(512_000);
    await waitFor(() => expect([field.value, unit().value]).toEqual(["500", "KB"]));
  });

  it("keeps the exact stored bytes when only another field changes", async () => {
    stored.minSizeBytes = 1_500_001;
    render(OptionsApp);
    await waitFor(async () => expect((await size()).value).toBe("1.43"));
    await fireEvent.input(screen.getByLabelText("Never capture these file types"), { target: { value: "txt" } });
    await save();
    expect(saved().at(-1)!.settings).toMatchObject({ minSizeBytes: 1_500_001, excludeExtensions: ["txt"] });
  });

  it("limits the threshold to 10 GB and refuses an empty or negative number", async () => {
    render(OptionsApp);
    const field = await size();
    await waitFor(() => expect(field.value).toBe("1"));
    // The browser says at the field what is wrong, and the form is not sent.
    for (const value of ["99999999", "", "-5"]) {
      await fireEvent.input(field, { target: { value } });
      await save();
      expect(field.checkValidity(), value).toBe(false);
      expect(saved(), value).toHaveLength(0);
    }
    await fireEvent.input(field, { target: { value: "10240" } });
    await save();
    expect(saved().at(-1)!.settings.minSizeBytes).toBe(MAX_MIN_SIZE_BYTES);
  });

  it("has nothing left of the unfinished sign-in setting, and forgets its stored value", async () => {
    const { container } = render(OptionsApp);
    await screen.findByText("Connected v0.1.0");
    expect(container.textContent).not.toMatch(/planned|not yet active|power user/i);
    expect(sanitizeSettings({ ...stored, authCaptureHosts: ["intranet.example"] })).toEqual(defaultSettings());
  });

  it("removes a site from its list", async () => {
    stored.bypassHosts = [{ host: "a.example", includeSubdomains: false }];
    stored.trustedHosts = [{ host: "b.example", includeSubdomains: true }];
    render(OptionsApp);
    const item = (await screen.findByText("b.example")).closest("li")!;
    expect(item.textContent).toContain("and subdomains");
    await fireEvent.click(within(item).getByRole("button", { name: "Remove b.example" }));
    expect(saved().at(-1)!.settings).toMatchObject({ trustedHosts: [], bypassHosts: [{ host: "a.example" }] });
  });
});

describe("size of the threshold", () => {
  it.each([
    [0, 0, "MB"],
    [1, 0, "KB"],
    [512_000, 500, "KB"],
    [1_048_575, 1024, "KB"],
    [1_048_576, 1, "MB"],
    [MAX_MIN_SIZE_BYTES, 10_240, "MB"],
  ] as const)("%i bytes read as %d %s", (bytes, value, unit) => {
    expect(splitSize(bytes)).toEqual({ value, unit });
  });

  it("returns whole bytes, or null", () => {
    expect(joinSize(1.5, "KB")).toBe(1536);
    expect(joinSize(0.001, "KB")).toBe(1);
    expect(joinSize(0, "MB")).toBe(0);
    for (const bad of [null, undefined, NaN, Infinity, -1]) expect(joinSize(bad, "MB")).toBeNull();
  });
});

describe("options page, changes from elsewhere", () => {
  const change = (next: Partial<ExtensionSettings>) => {
    stored = { ...stored, ...next };
    for (const [listener] of onChanged.addListener.mock.calls) {
      (listener as (c: object, area: string) => void)({ [SETTINGS_STORAGE_KEY]: { newValue: stored } }, "local");
    }
  };
  beforeEach(() => onChanged.addListener.mockReset());

  it("takes over what the popup changed, and keeps what is being typed", async () => {
    render(OptionsApp);
    const never = await screen.findByLabelText("Never capture these file types");
    await waitFor(() => expect(onChanged.addListener).toHaveBeenCalled());
    await fireEvent.input(never, { target: { value: "txt" } });
    change({ bypassHosts: [{ host: "new.example", includeSubdomains: false }] });
    expect(await screen.findByText("new.example")).toBeTruthy();
    expect(never).toHaveProperty("value", "txt");
    await save();
    const last = saved().at(-1)!.settings;
    expect(last.bypassHosts.map((r) => r.host)).toEqual(["new.example"]);
    expect(last.excludeExtensions).toEqual(["txt"]);
  });

  it("does not store unsaved text when only a site is added", async () => {
    render(OptionsApp);
    await fireEvent.input(await screen.findByLabelText("Never capture these file types"), { target: { value: "txt" } });
    await fireEvent.input(screen.getByLabelText("Site to leave to the browser"), { target: { value: "a.example" } });
    await fireEvent.click(screen.getAllByRole("button", { name: "Add" })[0]!);
    const last = saved().at(-1)!.settings;
    expect(last.bypassHosts).toEqual([{ host: "a.example", includeSubdomains: false }]);
    expect(last.excludeExtensions).toEqual(defaultSettings().excludeExtensions);
  });

  it("lists the sites without the button on videos, and shows it there again", async () => {
    stored = { ...stored, videoButtonMutedHosts: ["quiet.example"] };
    render(OptionsApp);
    await fireEvent.click(await screen.findByRole("button", { name: "Show again quiet.example" }));
    expect(sendMessage).toHaveBeenCalledWith({ type: "unmute_video_host", host: "quiet.example" });
    await waitFor(() => expect(screen.queryByText("quiet.example")).toBeNull());
  });

  it("says that nothing was saved when the background page does not answer", async () => {
    render(OptionsApp);
    const field = await size();
    await waitFor(() => expect(field.value).toBe("1"));
    sendMessage.mockImplementation(async () => ({ error: "not_done" }));
    await save();
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("The settings were not saved."));
  });
});
