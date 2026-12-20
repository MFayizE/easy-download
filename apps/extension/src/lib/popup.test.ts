// @vitest-environment jsdom
import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "./settings";
import type { HostStatusSnapshot } from "./types";

const mockSnapshot: HostStatusSnapshot = {
  connection: "connected",
  daemonVersion: "0.1.0",
  hostVersion: "0.1.0",
  status: {
    activeDownloads: 2,
    queued: 1,
    globalBps: 2 * 1024 * 1024,
    awaitingRefresh: 1,
    maxConcurrent: 4,
  },
  attention: [
    {
      id: "0190a3f2-7b1c-7d2e-9a4b-000000000001",
      filename: "expired.iso",
      host: "cdn.example.com",
      age_secs: 120,
    },
  ],
  recent: [
    {
      id: "0190a3f2-7b1c-7d2e-9a4b-000000000002",
      filename: "ubuntu.iso",
      state: "Running",
      ts: 1_000,
    },
  ],
  log: [],
  pendingTrustHost: "files.example.com",
  bypassNextUntil: 0,
  permissionsGranted: { webRequest: true, allUrls: true, cookies: false },
  settings: defaultSettings(),
};

const { sendMessage, tabsQuery, portDisconnect } = vi.hoisted(() => ({
  sendMessage: vi.fn(),
  tabsQuery: vi.fn(async () => [{ url: "https://example.com/downloads" }]),
  portDisconnect: vi.fn(),
}));

vi.mock("wxt/browser", () => ({
  browser: {
    runtime: {
      sendMessage,
      openOptionsPage: vi.fn(),
      connect: vi.fn(() => ({
        onMessage: { addListener: vi.fn() },
        onDisconnect: { addListener: vi.fn() },
        disconnect: portDisconnect,
      })),
    },
    tabs: {
      query: tabsQuery,
    },
    permissions: {
      request: vi.fn(async () => true),
      contains: vi.fn(async () => true),
    },
  },
}));

import PopupApp from "../../entrypoints/popup/App.svelte";

describe("Popup accessibility & controls", () => {
  beforeEach(() => {
    sendMessage.mockReset();
    sendMessage.mockImplementation(async (msg: { type: string }) => {
      if (msg.type === "get_snapshot" || msg.type === "pause_all" || msg.type === "resume_all") {
        return mockSnapshot;
      }
      return defaultSettings();
    });
  });

  it("renders connection pill, live strip, switch ARIA, attention toggle, and polite live region", async () => {
    render(PopupApp);
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
    expect(screen.getByText(/2\.00 MB\/s/)).toBeTruthy();
    expect(screen.getByText(/2 active/)).toBeTruthy();
    expect(screen.getByText(/1 queued/)).toBeTruthy();

    const captureSwitch = screen.getByRole("switch", { name: /capture downloads/i });
    expect(captureSwitch.getAttribute("aria-checked")).toBe("true");

    const liveRegion = screen.getByRole("status");
    expect(liveRegion.getAttribute("aria-live")).toBe("polite");

    // Expand AwaitingRefresh card
    const attnBtn = screen.getByRole("button", { name: /awaiting refresh/i });
    expect(attnBtn.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(attnBtn);
    expect(attnBtn.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("expired.iso")).toBeTruthy();

    // Pending trust prompt is visible
    expect(screen.getByRole("button", { name: /trust files\.example\.com/i })).toBeTruthy();

    // Keyboard-accessible bypass button triggers message & updates live region
    const bypassBtn = screen.getByRole("button", { name: /bypass 10s/i });
    await fireEvent.click(bypassBtn);
    expect(sendMessage).toHaveBeenCalledWith({ type: "arm_bypass_next" });

    // Per-site bypass switch renders for active tab host and toggles cleanly
    const siteSwitch = await screen.findByRole("switch", { name: /bypass example\.com/i });
    expect(siteSwitch.getAttribute("aria-checked")).toBe("false");
    await fireEvent.click(siteSwitch);
    expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_site_bypass", host: "example.com" });
  });
});
