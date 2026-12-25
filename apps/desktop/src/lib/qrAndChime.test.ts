import { describe, expect, it } from "vitest";
import { isQuietHours, playCompletionChime } from "./chime";
import { encodeQrMatrix } from "./qrSvg";

describe("offline QR code encoder (Phase 10)", () => {
  it("encodes local LAN Web UI URLs with valid finder patterns", () => {
    const qr = encodeQrMatrix("http://192.168.1.42:7890/");
    const dark = (row: number, column: number) => qr?.modules[row]?.[column];
    expect(qr?.size).toBe(25); // Version 2 (25x25)
    expect(qr?.modules).toHaveLength(25);
    // Top-left finder pattern outer corners and center are dark
    expect(dark(0, 0)).toBe(true);
    expect(dark(3, 3)).toBe(true);
    expect(dark(1, 1)).toBe(false);
    // Separator around finder pattern is light
    expect(dark(7, 0)).toBe(false);
  });

  it("returns null for empty or oversized strings", () => {
    expect(encodeQrMatrix("   ")).toBeNull();
    expect(encodeQrMatrix("x".repeat(200))).toBeNull();
  });
});

describe("completion chime & quiet hours (Phase 10)", () => {
  it("detects Quiet Hours between 22:00 and 07:00", () => {
    expect(isQuietHours(new Date(2026, 0, 1, 23, 15))).toBe(true);
    expect(isQuietHours(new Date(2026, 0, 1, 6, 45))).toBe(true);
    expect(isQuietHours(new Date(2026, 0, 1, 14, 0))).toBe(false);
  });

  it("suppresses chime when disabled or during Quiet Hours", () => {
    expect(playCompletionChime({ enabled: false, quietHours: false })).toBe(false);
    expect(
      playCompletionChime({ enabled: true, quietHours: true, now: new Date(2026, 0, 1, 23, 0) }),
    ).toBe(false);
  });
});
