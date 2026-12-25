// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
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
  permissionsGranted: { allUrls: true, cookies: false },
  settings: defaultSettings(),
};

const { sendMessage, tabsQuery, portDisconnect, requestPermission } = vi.hoisted(() => ({
  requestPermission: vi.fn(async () => true),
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
      request: requestPermission,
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

  afterEach(cleanup);

  it("renders connection pill, live strip, switch ARIA, attention toggle, and polite live region", async () => {
    render(PopupApp);
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
    expect(screen.getByText(/2\.00 MB\/s/)).toBeTruthy();
    expect(screen.getByText(/2 active/)).toBeTruthy();
    expect(screen.getByText(/1 queued/)).toBeTruthy();

    const captureSwitch = screen.getByRole("switch", { name: /capture downloads/i });
    expect(captureSwitch).toHaveProperty("checked", true);

    const liveRegion = screen.getByRole("status");
    expect(liveRegion.getAttribute("aria-live")).toBe("polite");

    // Expand the card with expired links
    const attnBtn = screen.getByRole("button", { name: /needs attention/i });
    expect(attnBtn.getAttribute("aria-expanded")).toBe("false");
    await fireEvent.click(attnBtn);
    expect(attnBtn.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText("expired.iso")).toBeTruthy();
    expect(screen.getByText(/Link expired · cdn\.example\.com/)).toBeTruthy();

    // Pending trust prompt is visible
    expect(screen.getByRole("button", { name: /trust files\.example\.com/i })).toBeTruthy();

    // Keyboard-accessible pause button triggers message & updates live region
    const bypassBtn = screen.getByRole("button", { name: "Pause capture for 10 seconds" });
    await fireEvent.click(bypassBtn);
    expect(sendMessage).toHaveBeenCalledWith({ type: "arm_bypass_next" });

    // One switch for the site of the tab
    const siteSwitch = await screen.findByRole("switch", { name: /capture from example\.com/i });
    expect(siteSwitch).toHaveProperty("checked", true);
    await waitFor(() => expect(siteSwitch).toHaveProperty("disabled", false));
    await fireEvent.click(siteSwitch);
    expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_site_bypass", host: "example.com" });
  });

  it("has switches with a name from their label, which show what is true and not what was clicked", async () => {
    render(PopupApp);
    const capture = await screen.findByRole("switch", { name: "Capture downloads" });
    const videos = screen.getByRole("switch", { name: "Button on videos" });
    const site = await screen.findByRole("switch", { name: "Capture from example.com" });
    expect([capture.id, videos.id, site.id]).toEqual(["sw-capture", "sw-video", "sw-site"]);
    for (const el of [capture, videos, site]) {
      expect(el.classList.contains("switch")).toBe(true);
      expect(document.querySelector<HTMLLabelElement>(`label[for="${el.id}"]`)?.htmlFor).toBe(el.id);
    }
    await fireEvent.click(capture);
    expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_capture", enabled: false });
    // The background page still says that capture is on.
    await waitFor(() => expect(capture).toHaveProperty("disabled", false));
    expect(capture).toHaveProperty("checked", true);
  });

  it("uses icons, not text glyphs, for states", async () => {
    const { container } = render(PopupApp);
    const pill = (await screen.findByText("Connected v0.1.0")).closest(".badge")!;
    expect(pill.querySelector("svg.icon")).toBeTruthy();
    expect(container.textContent).not.toMatch(/[●◐○⚠↓▾▸✓✕]/u);
    expect(container.querySelector("img")).toBeNull();
  });

  it("lists what was sent, with the age, and marks an expired link", async () => {
    const id = mockSnapshot.attention[0]!.id;
    sendMessage.mockImplementation(async () => ({
      ...mockSnapshot,
      recent: [
        { id: "a", filename: "ubuntu.iso", state: "Running", ts: Date.now() - 180_000 },
        { id, filename: "expired.iso", state: "Running", ts: Date.now() - 7_200_000 },
      ],
    }));
    render(PopupApp);
    const list = within(await screen.findByRole("region", { name: "Sent to Downdeck" }));
    expect(list.getAllByRole("listitem").map((li) => li.textContent?.trim().replace(/\s+/g, " "))).toEqual([
      "ubuntu.iso 3m ago",
      "expired.iso Link expired",
    ]);
  });

  it.each([
    ["host_missing", "Setup needed", "Open Downdeck to finish setup"],
    ["daemon_offline", "Not running", "Downdeck is not running."],
    ["update_required", "Update required", /Update both/],
  ] as const)("explains %s in plain words, without a command", async (connection, pill, text) => {
    sendMessage.mockImplementation(async () => ({ ...mockSnapshot, connection }));
    const { container } = render(PopupApp);
    expect(await screen.findByText(pill)).toBeTruthy();
    expect(screen.getByText(text)).toBeTruthy();
    expect(container.querySelector("code")).toBeNull();
    expect(container.textContent).not.toMatch(/native-host|daemon/);
    expect(screen.getByRole("button", { name: "Pause all" })).toHaveProperty("disabled", true);
  });

  it("captures without a permission, and asks for the sites only for the button on videos", async () => {
    requestPermission.mockClear();
    sendMessage.mockImplementation(async () => ({
      ...mockSnapshot,
      permissionsGranted: { allUrls: false, cookies: false },
    }));
    render(PopupApp);
    const capture = await screen.findByRole("switch", { name: "Capture downloads" });
    const videos = screen.getByRole("switch", { name: "Button on videos" });
    await waitFor(() => expect(capture).toHaveProperty("disabled", false));
    expect([capture, videos].map((el) => (el as HTMLInputElement).checked)).toEqual([true, false]);
    await fireEvent.click(capture);
    await waitFor(() => expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_capture", enabled: false }));
    expect(requestPermission).not.toHaveBeenCalled();

    // The question can close the popup, so the setting does not wait for the answer.
    let answer: (granted: boolean) => void = () => {};
    requestPermission.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
    await waitFor(() => expect(videos).toHaveProperty("disabled", false));
    await fireEvent.click(videos);
    expect(requestPermission).toHaveBeenCalledWith({ origins: ["<all_urls>"] });
    await waitFor(() => expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_video_button", enabled: true }));
    answer(false);
    await waitFor(() => expect(document.querySelector('[aria-live="polite"]')?.textContent).toMatch(/Without the access/));
  });

  it("switches the button on videos off without a question", async () => {
    requestPermission.mockClear();
    render(PopupApp);
    const videos = await screen.findByRole("switch", { name: "Button on videos" });
    await waitFor(() => expect(videos).toHaveProperty("checked", true));
    await fireEvent.click(videos);
    expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_video_button", enabled: false });
    expect(requestPermission).not.toHaveBeenCalled();
  });

  it("shows capture as off, and cannot switch it, while the browser is not connected", async () => {
    sendMessage.mockImplementation(async () => ({ ...mockSnapshot, connection: "host_missing" }));
    render(PopupApp);
    await screen.findByText("Setup needed");
    const capture = screen.getByRole("switch", { name: "Capture downloads" });
    expect(capture).toHaveProperty("checked", false);
    for (const control of [
      capture,
      screen.getByRole("switch", { name: "Button on videos" }),
      await screen.findByRole("switch", { name: "Capture from example.com" }),
      screen.getByRole("button", { name: "Pause capture for 10 seconds" }),
    ]) {
      expect(control).toHaveProperty("disabled", true);
    }
  });

  it.each([
    ["button", "Pause all"],
    ["button", "Pause capture for 10 seconds"],
    ["switch", "Capture downloads"],
    ["switch", "Button on videos"],
    ["button", "Dismiss"],
    ["button", "Trust files.example.com"],
  ] as const)("does not report a success when it was not done: %s %s", async (role, name) => {
    sendMessage.mockImplementation(async (msg: { type: string }) =>
      msg.type === "get_snapshot" ? mockSnapshot : { error: "not_done" },
    );
    render(PopupApp);
    await screen.findByText("Connected v0.1.0");
    await fireEvent.click(screen.getByRole(role, { name }));
    const live = document.querySelector('[aria-live="polite"]');
    await waitFor(() => expect(live?.textContent?.trim()).toBe("That did not work."));
    await waitFor(() => expect(screen.getByRole(role, { name })).toHaveProperty("disabled", false));
  });

  it.each([
    ["host_error", /Something did not work in Downdeck\./],
    ["confirm_timeout", /did not start in time/],
    ["awaitingrefresh", /wants a login/],
    ["a_new_code", /Something did not work/],
    ["That file is not the one that expired.", /not the one that expired/],
  ])("says in words why the browser kept a download: %s", async (reason, words) => {
    sendMessage.mockImplementation(async () => ({
      ...mockSnapshot,
      log: [{ ts: 1, outcome: "fail_open", reason }],
    }));
    const { container } = render(PopupApp);
    expect((await screen.findByText(/The browser kept the last download\./)).textContent).toMatch(words);
    expect(container.textContent).not.toMatch(/[a-z]+_[a-z]+|awaitingrefresh/);
  });
});
