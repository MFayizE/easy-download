// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "./settings";

const { sendMessage, request } = vi.hoisted(() => ({ sendMessage: vi.fn(), request: vi.fn() }));
vi.mock("wxt/browser", () => ({ browser: { runtime: { sendMessage }, permissions: { request } } }));

import WelcomeApp from "../../entrypoints/welcome/App.svelte";

let snapshot: { connection: string; permissionsGranted: { allUrls: boolean; cookies: boolean } };
const button = () => screen.queryByRole("button", { name: "Show a download button on videos" });

beforeEach(() => {
  snapshot = { connection: "connected", permissionsGranted: { allUrls: false, cookies: false } };
  sendMessage.mockReset().mockImplementation(async ({ type }: { type: string }) =>
    type === "get_snapshot" ? { ...snapshot, daemonVersion: "0.1.0", settings: defaultSettings() } : defaultSettings(),
  );
  request.mockReset().mockImplementation(async () => (snapshot.permissionsGranted.allUrls = true));
});
afterEach(cleanup);

describe("welcome page", () => {
  it("says where downloads go, and has one button, which asks for the sites", async () => {
    render(WelcomeApp);
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Your downloads now go to Downdeck" })).toBeTruthy();
    expect(screen.getAllByRole("button")).toHaveLength(1);
    await fireEvent.click(button()!);
    expect(request).toHaveBeenCalledWith({ origins: ["<all_urls>"] });
    expect(sendMessage).toHaveBeenCalledWith({ type: "toggle_video_button", enabled: true });
    expect(await screen.findByText("The button on videos is on.")).toBeTruthy();
    expect(button()).toBeNull();
  });

  it("keeps the button when the person says no", async () => {
    request.mockResolvedValue(false);
    render(WelcomeApp);
    await screen.findByText("Connected v0.1.0");
    await fireEvent.click(button()!);
    await waitFor(() => expect(screen.getByRole("status").textContent).toMatch(/Without the access/));
    expect(button()).toBeTruthy();
  });

  it("says what to do when the app is missing, and looks again when the person comes back", async () => {
    snapshot.connection = "host_missing";
    render(WelcomeApp);
    expect(await screen.findByRole("heading", { name: "One step left: connect this browser" })).toBeTruthy();
    expect(screen.queryByText(/downloads now go to Downdeck/)).toBeNull();
    await fireEvent.click(screen.getByRole("button", { name: "Check again" }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toMatch(/not connected yet/));
    snapshot.connection = "connected";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Your downloads now go to Downdeck" })).toBeTruthy();
  });

  it("looks again when its window gets the focus", async () => {
    snapshot.connection = "host_missing";
    render(WelcomeApp);
    await screen.findByRole("button", { name: "Check again" });
    snapshot.connection = "connected";
    window.dispatchEvent(new Event("focus"));
    expect(await screen.findByText("Connected v0.1.0")).toBeTruthy();
  });
});
