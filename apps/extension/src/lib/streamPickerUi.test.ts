// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "./settings";
import type { DetectedStream, StreamInspectionInfo } from "./streamSniffer";

const { sendMessage, sessionGet, sessionRemove, tabsGet } = vi.hoisted(() => ({
  sendMessage: vi.fn(),
  sessionGet: vi.fn(),
  sessionRemove: vi.fn(async () => {}),
  tabsGet: vi.fn(async (id: number) => ({ id, url: "https://example.com/watch" })),
}));

vi.mock("wxt/browser", () => ({
  browser: {
    runtime: {
      sendMessage,
      connect: vi.fn(() => ({ onMessage: { addListener: vi.fn() }, disconnect: vi.fn() })),
    },
    storage: { session: { get: sessionGet, remove: sessionRemove } },
    tabs: { query: vi.fn(async () => [{ id: 5, url: "https://example.com/watch" }]), get: tabsGet },
    permissions: { request: vi.fn(), contains: vi.fn() },
  },
}));

import PopupApp from "../../entrypoints/popup/App.svelte";
import { OPEN_PICKER_KEY } from "./streamPicker";

const stream = (name: string, kind: DetectedStream["kind"] = "hls"): DetectedStream => ({
  id: name,
  tabId: 5,
  url: `https://cdn.example/${name}`,
  host: "cdn.example",
  label: name,
  kind,
  contentType: "",
  seenAt: 0,
});

const paired: StreamInspectionInfo = {
  supported: true,
  drm: false,
  variants: [
    { id: 0, height: 1080, bandwidth: 5_000_000, supported: true },
    { id: 1, height: 720, bandwidth: 2_500_000, supported: true },
    { id: 2, height: 2160, bandwidth: 9_000_000, supported: false },
  ],
  audio: [
    { id: 0, name: "Deutsch", language: "de", default: false },
    { id: 1, name: "<img src=x onerror=alert(1)>", language: "en", default: true },
  ],
  durationMs: 65_000,
};

let streams: DetectedStream[];
let inspections: Record<string, unknown>;
let sendResult: unknown;
const sent = (type: string) =>
  sendMessage.mock.calls.map(([m]) => m as Record<string, unknown>).filter((m) => m.type === type);

beforeEach(() => {
  streams = [stream("master.m3u8"), stream("clip.mp4", "video")];
  inspections = { "https://cdn.example/master.m3u8": { ok: true, inspection: paired } };
  sendResult = { ok: true, id: "x" };
  location.hash = "";
  sessionGet.mockReset().mockResolvedValue({});
  sessionRemove.mockClear();
  sendMessage.mockReset().mockImplementation(async (msg: { type: string; url?: string }) => {
    if (msg.type === "get_tab_streams") return streams;
    if (msg.type === "inspect_stream") return inspections[msg.url ?? ""];
    if (msg.type === "send_stream") return sendResult;
    return {
      connection: "connected",
      status: { activeDownloads: 0, queued: 0, globalBps: 0, awaitingRefresh: 0 },
      attention: [],
      recent: [],
      log: [],
      bypassNextUntil: 0,
      permissionsGranted: { allUrls: true, cookies: false },
      settings: defaultSettings(),
    };
  });
});
afterEach(cleanup);

async function openPicker(): Promise<HTMLElement> {
  sessionGet.mockResolvedValue({ [OPEN_PICKER_KEY]: Date.now() });
  render(PopupApp);
  return await screen.findByRole("region", { name: "Save video" });
}

describe("stream picker (M7.2)", () => {
  it("opens from the shortcut, pairs video with the default audio and makes no request itself", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockRejectedValue(new Error("no network"));
    const xhrSpy = vi.spyOn(XMLHttpRequest.prototype, "open");
    const picker = await openPicker();
    const video = (await within(picker).findByLabelText("Quality")) as HTMLSelectElement;
    const audio = within(picker).getByLabelText("Audio") as HTMLSelectElement;
    expect([...video.options].map((o) => [o.text, o.disabled])).toEqual([
      ["Best quality", false],
      ["1080p · 5.0 Mbit/s", false],
      ["720p · 2.5 Mbit/s", false],
      ["2160p · 9.0 Mbit/s (not supported)", true],
    ]);
    expect(audio.value).toBe("1");
    // Names from the site are text, not markup.
    expect(picker.querySelector("img")).toBeNull();
    expect(audio.selectedOptions[0]?.text).toBe("<img src=x onerror=alert(1)> (en)");

    await fireEvent.change(video, { target: { value: "1" } });
    await fireEvent.click(within(picker).getByRole("button", { name: "Download as MP4" }));
    await within(picker).findByRole("button", { name: "Sent to Downdeck" });
    expect(sent("send_stream")).toEqual([
      { type: "send_stream", tabId: 5, url: "https://cdn.example/master.m3u8", variantId: 1, audioId: 1 },
    ]);
    expect(sent("inspect_stream")).toHaveLength(1);
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(xhrSpy).not.toHaveBeenCalled();
    expect(sessionRemove).toHaveBeenCalledWith(OPEN_PICKER_KEY);
    fetchSpy.mockRestore();
    xhrSpy.mockRestore();
  });

  it("shows the list instead when the tab has only plain files", async () => {
    streams = [stream("clip.mp4", "video")];
    sessionGet.mockResolvedValue({ [OPEN_PICKER_KEY]: Date.now() });
    render(PopupApp);
    const list = await screen.findByRole("region", { name: "Videos on this page" });
    expect(within(list).getByText("clip.mp4")).toBeTruthy();
    expect(within(list).getByRole("button", { name: "Download" })).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Save video" })).toBeNull();
  });

  it("offers no download for DRM, in the picker or in the list", async () => {
    inspections = {
      "https://cdn.example/master.m3u8": {
        ok: true,
        inspection: { supported: false, drm: true, reason: "copy protection", variants: [], audio: [] },
      },
    };
    const picker = await openPicker();
    expect(await within(picker).findByText("DRM — Unsupported")).toBeTruthy();
    expect(within(picker).getByText("copy protection")).toBeTruthy();
    expect(within(picker).queryByRole("button", { name: /Download/ })).toBeNull();
    // Only the progressive file keeps its button.
    await fireEvent.click(within(picker).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.getAllByRole("button", { name: "Download" })).toHaveLength(1));
  });

  it("asks for an update when the application is older, without another try", async () => {
    inspections = { "https://cdn.example/master.m3u8": { ok: false, error: "update_app" } };
    const picker = await openPicker();
    expect((await within(picker).findByRole("alert")).textContent).toContain("Update the Downdeck app");
    expect(sent("inspect_stream")).toHaveLength(1);
    expect(within(picker).queryByRole("button", { name: /Download/ })).toBeNull();
  });

  it("lists only segmented streams and is reachable without the shortcut", async () => {
    render(PopupApp);
    const choose = await screen.findAllByRole("button", { name: "Choose…" });
    expect(choose).toHaveLength(1);
    expect(screen.queryByRole("region", { name: "Save video" })).toBeNull();
    await waitFor(() => expect(choose[0]?.hasAttribute("disabled")).toBe(false));
    await fireEvent.click(choose[0] as HTMLElement);
    const picker = await screen.findByRole("region", { name: "Save video" });
    expect((within(picker).getByLabelText("Video") as HTMLSelectElement).options).toHaveLength(1);
    await fireEvent.click(within(picker).getByRole("button", { name: "Close" }));
    expect(screen.queryByRole("region", { name: "Save video" })).toBeNull();
  });

  it("uses the tab named in the address when it runs in its own window", async () => {
    location.hash = "#picker=42";
    streams = [];
    render(PopupApp);
    expect(await screen.findByText(/No video was found on this tab/)).toBeTruthy();
    expect(tabsGet).toHaveBeenCalledWith(42);
    expect(sent("get_tab_streams")).toEqual([{ type: "get_tab_streams", tabId: 42 }]);
  });

  it("ignores an old shortcut request", async () => {
    sessionGet.mockResolvedValue({ [OPEN_PICKER_KEY]: Date.now() - 60_000 });
    render(PopupApp);
    await screen.findAllByRole("button", { name: "Choose…" });
    expect(screen.queryByRole("region", { name: "Save video" })).toBeNull();
  });
});
