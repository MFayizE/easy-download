import { describe, expect, it } from "vitest";
import {
  buildSegmentLayout,
  computePreviewZones,
  drawFileMap,
  MAX_PREVIEW_ZONE_BYTES,
  MIB,
  shouldUseCanvas,
} from "./segmentGeometry";

describe("segmentGeometry", () => {
  it("switches from SVG to canvas strictly above 64 segments", () => {
    expect(shouldUseCanvas(1)).toBe(false);
    expect(shouldUseCanvas(64)).toBe(false);
    expect(shouldUseCanvas(65)).toBe(true);
    expect(shouldUseCanvas(128)).toBe(true);
  });

  it("assigns overlapping tail-chunk hedge to lane 1 and aligns 1 MiB verified boundary", () => {
    const layout = buildSegmentLayout(
      [
        { id: 0, start: 0, end: 8 * MIB, cursor: 8 * MIB, bps: 0 },
        { id: 1, start: 8 * MIB, end: 16 * MIB, cursor: 10 * MIB + 512, bps: 1000 },
        { id: 2, start: 12 * MIB, end: 16 * MIB, cursor: 13 * MIB, bps: 50000 },
      ],
      16 * MIB,
    );
    expect(layout[0]?.lane).toBe(0);
    expect(layout[0]?.isHedge).toBe(false);
    expect(layout[1]?.lane).toBe(0);
    expect(layout[1]?.verifiedBoundaryByte).toBe(10 * MIB);
    expect(layout[2]?.lane).toBe(1);
    expect(layout[2]?.isHedge).toBe(true);
  });

  it("computes HeadTailPreview zones as 2% head + 2% tail capped at 16 MiB", () => {
    expect(computePreviewZones(100 * MIB, false)).toEqual([]);
    const small = computePreviewZones(100 * MIB, true);
    expect(small).toHaveLength(2);
    expect(small[0]?.end).toBe(2 * MIB);
    expect(small[1]?.start).toBe(98 * MIB);

    const huge = computePreviewZones(10 * 1024 * MIB, true);
    expect(huge[0]?.end).toBe(MAX_PREVIEW_ZONE_BYTES);
    expect((huge[1]?.end ?? 0) - (huge[1]?.start ?? 0)).toBe(MAX_PREVIEW_ZONE_BYTES);
  });

  it("draws each connection in its own part of the file, with a head only where it writes", () => {
    const layout = buildSegmentLayout(
      [
        { id: 0, start: 0, end: 50 * MIB, cursor: 25 * MIB, bps: 1000 },
        { id: 1, start: 50 * MIB, end: 100 * MIB, cursor: 100 * MIB, bps: 0 },
      ],
      100 * MIB,
    );
    expect(drawFileMap(layout, 1000, 20)).toEqual({
      loaded: "M0 0H250V20H0zM500 0H1000V20H500z",
      seams: "M500 0V20",
      heads: "M250 0V20",
    });
    expect(drawFileMap([], 1000, 20)).toEqual({ loaded: "", seams: "", heads: "" });
  });
});
