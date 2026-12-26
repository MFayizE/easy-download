import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const apiMock = vi.hoisted(() => ({
  getNetworkSettings: vi.fn(),
  listNetworkInterfaces: vi.fn(),
  getPostprocSettings: vi.fn(),
  updateNetworkSettings: vi.fn(),
  vaultSetSecret: vi.fn(),
  vaultDeleteSecret: vi.fn(),
}));
vi.mock("./ipc", () => ({ api: apiMock }));

import NetworkProtocols from "./components/settings/NetworkProtocols.svelte";

const iface = (over: Record<string, unknown>) => ({
  name: "eth0",
  friendly_name: "Ethernet",
  index: 2,
  ipv6_index: 0,
  ips: ["192.168.1.20"],
  is_up: true,
  is_loopback: false,
  ...over,
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

function prime(bindInterface: string | null) {
  // As the daemon answers: what is empty is left out.
  apiMock.getNetworkSettings.mockResolvedValue({
    dns_mode: "system",
    ...(bindInterface && { bind_interface: bindInterface }),
    vpn_kill_switch: true,
  });
  apiMock.listNetworkInterfaces.mockResolvedValue([iface({}), iface({ name: "lo", friendly_name: "Loopback", ips: ["127.0.0.1"], is_loopback: true })]);
  apiMock.getPostprocSettings.mockResolvedValue({ vault_configured: { memory_only: true } });
}

describe("NetworkProtocols interface binding", () => {
  it("offers OS interface names AND their local IPs as selectable options", async () => {
    prime(null);
    render(NetworkProtocols);
    const select = (await screen.findByLabelText(/Download only through this network interface/i)) as HTMLSelectElement;
    const values = Array.from(select.options).map((o) => o.value);
    expect(values).toEqual(["", "eth0", "192.168.1.20", "lo"]);
  });

  it("keeps an armed but currently-offline target visible and selected", async () => {
    prime("wg-corp");
    render(NetworkProtocols);
    const select = (await screen.findByLabelText(/Download only through this network interface/i)) as HTMLSelectElement;
    await waitFor(() => expect(select.value).toBe("wg-corp"));
    const stale = Array.from(select.options).find((o) => o.value === "wg-corp");
    expect(stale?.textContent).toContain("[OFFLINE / NOT FOUND]");
  });
});

describe("the proxy", () => {
  const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
  const save = () => fireEvent.click(screen.getByRole("button", { name: "Save network settings" }));

  it("keeps its password in the vault only, and removes it with the proxy", async () => {
    prime(null);
    render(NetworkProtocols);
    const kind = await screen.findByLabelText("Proxy");
    expect(screen.queryByLabelText("Server")).toBeNull();
    await fireEvent.change(kind, { target: { value: "socks5h" } });
    await fireEvent.input(field("Server"), { target: { value: " proxy.example " } });
    await fireEvent.input(field("Port"), { target: { value: "1080" } });
    expect(screen.queryByLabelText("Password")).toBeNull();
    await fireEvent.input(screen.getByLabelText(/^Name/), { target: { value: "me" } });
    await fireEvent.input(field("Password"), { target: { value: "secret word" } });
    await save();
    await screen.findByText("Network settings saved.");
    const sent = apiMock.updateNetworkSettings.mock.lastCall?.[0];
    expect(sent.proxy).toEqual({ scheme: "socks5h", host: "proxy.example", port: 1080, username: "me" });
    expect(JSON.stringify(sent)).not.toContain("secret word");
    const secret = { kind: "proxy_password", secret: "secret word" };
    expect(apiMock.vaultSetSecret.mock.calls).toEqual([[secret]]);
    expect(field("Password").value).toBe("");
    expect(field("Password").placeholder).toMatch(/Saved/);
    expect(screen.queryByText("Not saved yet")).toBeNull();

    await fireEvent.change(kind, { target: { value: "" } });
    await save();
    await waitFor(() => expect(apiMock.vaultDeleteSecret).toHaveBeenCalledWith({ kind: "proxy_password" }));
    expect(apiMock.updateNetworkSettings.mock.lastCall?.[0].proxy).toBeNull();
  });

  it("shows what is saved and leaves the rest alone", async () => {
    prime("eth0");
    const proxy = { scheme: "http", host: "proxy.example", port: 8080 };
    const now = await apiMock.getNetworkSettings();
    apiMock.getNetworkSettings.mockResolvedValue({ ...now, proxy });
    render(NetworkProtocols);
    expect((await screen.findByLabelText<HTMLInputElement>("Server")).value).toBe("proxy.example");
    await fireEvent.input(field("Port"), { target: { value: "3128" } });
    await save();
    await screen.findByText("Network settings saved.");
    expect(apiMock.updateNetworkSettings).toHaveBeenCalledWith(
      expect.objectContaining({
        bind_interface: "eth0",
        vpn_kill_switch: true,
        proxy: { ...proxy, port: 3128, username: null },
      }),
    );
    expect(apiMock.vaultSetSecret).not.toHaveBeenCalled();
    expect(apiMock.vaultDeleteSecret).not.toHaveBeenCalled();
  });
});
