import type { NetworkInterfaceDto } from "./types";

export interface BindOption {
  /** Value persisted as `bind_interface` (OS interface name or a local IP literal). */
  value: string;
  label: string;
  kind: "default" | "interface" | "ip" | "missing";
}

/** Link-local IPv6 needs a scope id and cannot be used for an unprivileged local bind. */
function isBindableIp(ip: string): boolean {
  const lower = ip.toLowerCase();
  return !lower.startsWith("fe80:") && !lower.startsWith("169.254.");
}

/**
 * Builds the `<select>` options for the VPN interface binding control:
 * the default route, every OS interface by name, every interface's assigned unicast IP(s)
 * (the unprivileged Linux local-IP binding path), and — if the persisted `current` value is not
 * among them (e.g. an armed VPN adapter that is currently DOWN or unplugged) — an explicit
 * `[OFFLINE / NOT FOUND]` entry so opening/saving Settings never hides or silently resets an
 * armed kill-switch target.
 */
export function buildBindOptions(
  interfaces: NetworkInterfaceDto[],
  current: string,
): BindOption[] {
  const options: BindOption[] = [{ value: "", label: "Default OS route", kind: "default" }];
  const seen = new Set<string>([""]);
  for (const iface of interfaces) {
    if (!seen.has(iface.name)) {
      seen.add(iface.name);
      const state = iface.is_up ? "[UP]" : "[DOWN]";
      options.push({
        value: iface.name,
        label: `${iface.friendly_name} (${iface.name}) ${state}`,
        kind: "interface",
      });
    }
    if (iface.is_loopback) continue;
    for (const ip of iface.ips) {
      if (seen.has(ip) || !isBindableIp(ip)) continue;
      seen.add(ip);
      options.push({
        value: ip,
        label: `${ip} — ${iface.friendly_name} local IP ${iface.is_up ? "[UP]" : "[DOWN]"}`,
        kind: "ip",
      });
    }
  }
  const wanted = current.trim();
  if (wanted !== "" && !seen.has(wanted)) {
    const alias = interfaces.find(
      (i) => i.friendly_name.toLowerCase() === wanted.toLowerCase(),
    );
    options.push({
      value: wanted,
      label: alias
        ? `${wanted} (alias of ${alias.name}) ${alias.is_up ? "[UP]" : "[DOWN]"}`
        : `${wanted} [OFFLINE / NOT FOUND]`,
      kind: "missing",
    });
  }
  return options;
}
