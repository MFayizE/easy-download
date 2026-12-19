import type { SegmentProgressView, SegmentViewDto } from "./types";

export const SVG_SEGMENT_THRESHOLD = 64;
export const MIB = 1_048_576;
export const MAX_PREVIEW_ZONE_BYTES = 16 * MIB;

export interface NormalizedSegment {
  id: number;
  start: number;
  end: number;
  cursor: number;
  bps: number;
  state: string;
  lane: 0 | 1;
  isHedge: boolean;
  leftPct: number;
  widthPct: number;
  verifiedPct: number;
  verifiedBoundaryByte: number;
  verifiedBoundaryPct: number;
}

export interface PreviewZone {
  label: "head" | "tail";
  start: number;
  end: number;
  leftPct: number;
  widthPct: number;
}

export function shouldUseCanvas(segmentCount: number): boolean {
  return segmentCount > SVG_SEGMENT_THRESHOLD;
}

/** Converts live `SegmentProgressView[]` or persisted `SegmentViewDto[]` into uniform layout bars. */
export function buildSegmentLayout(
  raw: readonly (SegmentProgressView | SegmentViewDto)[],
  totalBytes: number | null,
): NormalizedSegment[] {
  if (raw.length === 0) return [];

  const unified = raw.map((s) =>
    "segmentId" in s
      ? {
          id: s.segmentId,
          start: s.startOffset,
          end: s.endOffset,
          cursor: s.verifiedCursor,
          bps: s.speedBps,
          state: s.state,
        }
      : {
          id: s.id,
          start: s.start,
          end: s.end,
          cursor: s.cursor,
          bps: s.bps,
          state: s.cursor >= s.end ? "Done" : s.bps > 0 ? "Active" : "Pending",
        },
  );

  unified.sort((a, b) => a.start - b.start || a.end - b.end || a.id - b.id);

  const maxEnd = unified.reduce((m, s) => Math.max(m, s.end), 0);
  const denom = Math.max(1, totalBytes ?? maxEnd, maxEnd);

  let lane0MaxEnd = -1;
  return unified.map((s) => {
    const start = Math.max(0, Math.min(denom, s.start));
    const end = Math.max(start, Math.min(denom, s.end));
    const cursor = Math.max(start, Math.min(end, s.cursor));
    const span = Math.max(0, end - start);

    // Overlapping span indicates a tail-chunk hedge racing on a secondary lane.
    const isHedge = start < lane0MaxEnd;
    const lane: 0 | 1 = isHedge ? 1 : 0;
    if (!isHedge && end > lane0MaxEnd) lane0MaxEnd = end;

    // 1 MiB aligned verified cursor marker (exact EOF if segment reached end).
    const verifiedBoundaryByte =
      cursor >= end ? end : start + Math.floor((cursor - start) / MIB) * MIB;

    return {
      id: s.id,
      start,
      end,
      cursor,
      bps: s.bps,
      state: s.state,
      lane,
      isHedge,
      leftPct: (start / denom) * 100,
      widthPct: (span / denom) * 100,
      verifiedPct: span > 0 ? ((cursor - start) / span) * 100 : 0,
      verifiedBoundaryByte,
      verifiedBoundaryPct: (verifiedBoundaryByte / denom) * 100,
    };
  });
}

/** Computes `HeadTailPreview` Priority-0 zones (`2%` head + `2%` tail, capped at `16 MiB`). */
export function computePreviewZones(
  totalBytes: number | null,
  enabled: boolean,
): PreviewZone[] {
  if (!enabled || totalBytes === null || totalBytes <= 0) return [];
  const zoneLen = Math.min(MAX_PREVIEW_ZONE_BYTES, Math.max(1, Math.floor(totalBytes * 0.02)));
  const headEnd = Math.min(totalBytes, zoneLen);
  const tailStart = Math.max(headEnd, totalBytes - zoneLen);
  const zones: PreviewZone[] = [
    {
      label: "head",
      start: 0,
      end: headEnd,
      leftPct: 0,
      widthPct: (headEnd / totalBytes) * 100,
    },
  ];
  if (tailStart < totalBytes) {
    zones.push({
      label: "tail",
      start: tailStart,
      end: totalBytes,
      leftPct: (tailStart / totalBytes) * 100,
      widthPct: ((totalBytes - tailStart) / totalBytes) * 100,
    });
  }
  return zones;
}
