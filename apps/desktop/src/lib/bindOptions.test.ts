import { describe, expect, it } from "vitest";
import { buildBindOptions } from "./bindOptions";
import type { NetworkInterfaceDto } from "./types";

const eth: NetworkInterfaceDto = {
  name: "eth0",
  friendly_name: "Ethernet",
  index: 2,
  ipv6_index: 2,
  ips: ["192.168.1.20", "fe80::1234", "2001:db8::20"],
  is_up: true,
  is_loopback: false,
};
const lo: NetworkInterfaceDto = {
  name: "lo",
  friendly_name: "Loopback",
  index: 1,
  ipv6_index: 1,
  ips: ["127.0.0.1", "::1"],
  is_up: true,
  is_loopback: true,
};
const tun: NetworkInterfaceDto = {
  name: "tun0",
  friendly_name: "WireGuard",
  index: 9,
  ipv6_index: 0,
  ips: ["10.8.0.2"],
  is_up: false,
  is_loopback: false,
};

describe("buildBindOptions", () => {
  it("lists default route, interface names and their unicast IPs as selectable values", () => {
    const opts = buildBindOptions([eth, lo, tun], "");
    const values = opts.map((o) => o.value);
    expect(values).toEqual(["", "eth0", "192.168.1.20", "2001:db8::20", "lo", "tun0", "10.8.0.2"]);
    expect(opts.find((o) => o.value === "10.8.0.2")?.kind).toBe("ip");
    expect(opts.find((o) => o.value === "tun0")?.label).toContain("[DOWN]");
  });

  it("skips link-local and loopback addresses for IP binding", () => {
    const values = buildBindOptions([eth, lo], "").map((o) => o.value);
    expect(values).not.toContain("fe80::1234");
    expect(values).not.toContain("127.0.0.1");
    expect(values).not.toContain("::1");
  });

  it("keeps an armed kill-switch target that is currently offline as an explicit option", () => {
    const opts = buildBindOptions([eth], "wg-corp");
    const stale = opts.find((o) => o.value === "wg-corp");
    expect(stale?.kind).toBe("missing");
    expect(stale?.label).toBe("wg-corp [OFFLINE / NOT FOUND]");
    // an offline local-IP target is preserved too
    expect(buildBindOptions([eth], "10.8.0.2").some((o) => o.value === "10.8.0.2" && o.kind === "missing")).toBe(true);
  });

  it("does not duplicate a target that is present", () => {
    const opts = buildBindOptions([eth, tun], "tun0");
    expect(opts.filter((o) => o.value === "tun0")).toHaveLength(1);
    expect(opts.some((o) => o.kind === "missing")).toBe(false);
    expect(buildBindOptions([eth], "192.168.1.20").some((o) => o.kind === "missing")).toBe(false);
  });

  it("labels a friendly-name alias instead of calling a live adapter missing", () => {
    const opts = buildBindOptions([tun], "WireGuard");
    const alias = opts.find((o) => o.value === "WireGuard");
    expect(alias?.label).toBe("WireGuard (alias of tun0) [DOWN]");
  });

  it("ignores blank current values", () => {
    expect(buildBindOptions([eth], "   ").some((o) => o.kind === "missing")).toBe(false);
  });
});
