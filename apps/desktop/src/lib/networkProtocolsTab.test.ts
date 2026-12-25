import { cleanup, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";

const apiMock = vi.hoisted(() => ({
  getNetworkSettings: vi.fn(),
  listNetworkInterfaces: vi.fn(),
  getPostprocSettings: vi.fn(),
  updateNetworkSettings: vi.fn(),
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
