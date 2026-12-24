import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import InspectorDrawer from "./components/InspectorDrawer.svelte";
import RefreshDialog from "./components/RefreshDialog.svelte";
import RulesEditor from "./components/RulesEditor.svelte";
import ScheduleEditor from "./components/ScheduleEditor.svelte";
import SegmentMap from "./components/SegmentMap.svelte";
import type { DownloadRow, RoutingRuleDto, ScheduleConfigDto } from "./types";

const baseRow: DownloadRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Completed",
  url: "https://example.com/file.iso",
  filename: "file.iso",
  destDir: "D:/Downloads",
  totalBytes: 1024,
  downloadedBytes: 1024,
  category: "Programs",
  priorityMode: "HeadTailPreview",
  filePresence: "Relocated",
  errorCode: null,
  createdAt: 1000,
  updatedAt: 2000,
  completedAt: 2000,
};

const defaultSchedule = (): ScheduleConfigDto => ({
  enabled: false,
  slots: Array.from({ length: 168 }, () => ({ mode: "unlimited" as const })),
  adaptive: {
    enabled: false,
    spikeThresholdMs: 50,
    minFloorBps: 256 * 1024,
    detectFullscreen: false,
  },
});

afterEach(() => cleanup());

describe("Part A regression tests", () => {
  const noop = () => {};

  it("shows Locate file for Relocated files and exposes checksum algo picker + expected hex", async () => {
    const onVerify = vi.fn().mockResolvedValue({
      matched: true,
      algo: "sha256",
      computedHex: "deadbeef".repeat(8),
      blake3Hex: "aa".repeat(32),
    });

    render(InspectorDrawer, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: baseRow,
      detail: null,
      liveSegments: null,
      logs: [],
      onClose: noop,
      onHeightChange: noop,
      onDockToggle: noop,
      onPause: noop,
      onResume: noop,
      onRestartFromZero: noop,
      onCancel: noop,
      onOpenFile: noop,
      onRevealInFolder: noop,
      onVerify,
      onOpenRefresh: noop,
      onOpenRelink: noop,
      onDelete: noop,
      onCopy: noop,
    });

    expect(screen.getByRole("button", { name: "Locate file" })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Verify" }));
    const select = screen.getByLabelText("Checksum algorithm") as HTMLSelectElement;
    await fireEvent.change(select, { target: { value: "sha256" } });
    const hexIn = screen.getByLabelText("Expected checksum hex (optional)");
    await fireEvent.input(hexIn, { target: { value: "deadbeef" } });
    await fireEvent.click(screen.getByRole("button", { name: "Run check" }));
    await waitFor(() =>
      expect(onVerify).toHaveBeenCalledWith(baseRow.id, "sha256", "deadbeef", false),
    );
  });

  it("surfaces daemon mismatch message on RefreshIdentityMismatch 409", async () => {
    const onRefresh = vi.fn().mockRejectedValue({
      kind: "api",
      status: 409,
      code: "RefreshIdentityMismatch",
      message: "Block 0 BLAKE3 changed",
    });

    render(RefreshDialog, {
      open: true,
      row: { ...baseRow, state: "AwaitingRefresh", filePresence: "NotFinalized" },
      onClose: noop,
      onRefresh,
      onRestartFromZero: async () => {},
    });

    await fireEvent.click(screen.getByRole("button", { name: "Check and continue" }));
    expect(await screen.findByText(/Block 0 BLAKE3 changed/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Restart from zero" })).toBeTruthy();
  });

  it("marks decorative SVG aria-hidden and copies [start, end) range on table Enter", async () => {
    const onCopyRange = vi.fn();
    const { container } = render(SegmentMap, {
      segments: [{ id: 0, start: 0, end: 1024, cursor: 512, bps: 100 }],
      totalBytes: 1024,
      headTailPreview: true,
      onCopyRange,
    });

    const visual = container.querySelector(".seg-visual");
    expect(visual?.getAttribute("aria-hidden")).toBe("true");
    const row = container.querySelector("tbody tr");
    expect(row).toBeTruthy();
    if (row) {
      await fireEvent.keyDown(row, { key: "Enter" });
      expect(onCopyRange).toHaveBeenCalledWith("[0, 1024)");
    }
  });
});

describe("M2.5 RulesEditor and ScheduleEditor", () => {
  it("runs live dry-run test and creates a routing rule", async () => {
    const onCreate = vi.fn().mockResolvedValue(undefined);
    const onTest = vi.fn().mockResolvedValue({
      matched: true,
      ruleId: "r1",
      ruleName: "ISOs",
      resolvedDestDir: "D:/ISOs",
      resolvedFilename: "ubuntu.iso",
      category: "ISOs",
      priorityMode: "NormalSegmented",
      validationError: null,
    });
    const rule: RoutingRuleDto = {
      id: "r1",
      priority: 10,
      enabled: true,
      name: "Existing ISO",
      matchDomainGlob: "*.ubuntu.com",
      matchMimeGlob: null,
      matchExtGlob: "iso",
      matchUrlRegex: null,
      minSizeBytes: null,
      maxSizeBytes: null,
      targetDir: "D:/ISOs",
      filenameTemplate: "{name}.{ext}",
      category: "ISOs",
      priorityMode: "NormalSegmented",
    };

    render(RulesEditor, {
      rules: [rule],
      onCreate,
      onUpdate: async () => {},
      onDelete: async () => {},
      onTest,
      onPickDirectory: async () => "D:/ISOs",
    });

    expect(screen.getByText("Existing ISO")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Test rule" }));
    expect(await screen.findByText(/Matched: ISOs/)).toBeTruthy();
  });

  it("edits 7×24 schedule cells via keyboard Space and saves", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(ScheduleEditor, {
      schedule: defaultSchedule(),
      onSave,
    });

    const cell = screen.getByRole("button", { name: "Mon 0:00 — Unlimited" });
    await fireEvent.keyDown(cell, { key: " " });
    await fireEvent.click(screen.getByRole("button", { name: "Save schedule" }));
    await waitFor(() => expect(onSave).toHaveBeenCalled());
    const saved = onSave.mock.calls[0]?.[0] as ScheduleConfigDto;
    expect(saved.slots[0]?.mode).toBe("cap_bps");
  });
});

describe("InspectorDrawer Peers tab (Phase 6 M6.3)", () => {
  const noop = () => {};
  it("loads the swarm view, with web-seed hosts, only on the Peers tab of a torrent", async () => {
    const loadPeers = vi.fn(async (id: string) => ({
      id,
      isTorrent: true,
      peerCount: 2,
      peers: [{ addr: "203.0.113.7:6881", bytesDownloaded: 2048, evicted: false }],
      peersRedacted: false,
      bytesFromPeers: 2048,
      bytesFromWebseeds: 1024,
      webseeds: [{ host: "mirror.example.org", bytesDownloaded: 1024, evicted: false }],
    }));
    const { rerender } = render(InspectorDrawer, {
      open: true,
      dock: "bottom",
      heightPx: 260,
      row: { ...baseRow, category: "torrent" },
      detail: null,
      liveSegments: null,
      logs: [],
      onClose: noop,
      onHeightChange: noop,
      onDockToggle: noop,
      onPause: noop,
      onResume: noop,
      onRestartFromZero: noop,
      onCancel: noop,
      onOpenFile: noop,
      onRevealInFolder: noop,
      onVerify: async () => null,
      onOpenRefresh: noop,
      onOpenRelink: noop,
      onDelete: noop,
      onCopy: noop,
      loadPeers,
    });
    expect(loadPeers).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("tab", { name: "Peers" }));
    expect(await screen.findByText(/203\.0\.113\.7:6881/)).toBeTruthy();
    expect(screen.getByText(/web seed mirror\.example\.org/)).toBeTruthy();
    expect(loadPeers).toHaveBeenCalledWith(baseRow.id);

    await rerender({ row: baseRow });
    expect(screen.queryByRole("tab", { name: "Peers" })).toBeNull();
    expect(screen.getByRole("tab", { name: "Overview" }).getAttribute("aria-selected")).toBe("true");
  });
});
