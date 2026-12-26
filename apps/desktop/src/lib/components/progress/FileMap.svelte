<script lang="ts">
  import { buildSegmentLayout, drawFileMap } from "../../segmentGeometry";
  import type { SegmentProgressView, SegmentViewDto } from "../../types";

  /** The whole file as one bar. Each connection fills its own part of it. */
  let {
    segments,
    downloadedBytes,
    totalBytes,
    tone,
  }: {
    segments: readonly (SegmentProgressView | SegmentViewDto)[];
    downloadedBytes: number;
    totalBytes: number;
    tone: "running" | "still" | "done";
  } = $props();

  const WIDTH = 1000;
  const HEIGHT = 20;

  const map = $derived.by(() => {
    const whole = { id: 0, start: 0, end: totalBytes, cursor: downloadedBytes, bps: 0 };
    const parts = tone === "done" || segments.length === 0 ? [whole] : segments;
    return drawFileMap(buildSegmentLayout(parts, totalBytes), WIDTH, HEIGHT);
  });
  const percent = $derived(
    tone === "done" ? 100 : Math.floor((downloadedBytes / Math.max(1, totalBytes)) * 100),
  );
</script>

<div
  class={`map ${tone}`}
  role="progressbar"
  aria-label="Progress"
  aria-valuemin={0}
  aria-valuemax={100}
  aria-valuenow={Math.min(100, percent)}
>
  <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} preserveAspectRatio="none" aria-hidden="true">
    <path class="loaded" d={map.loaded} />
    <path class="seams" d={map.seams} />
    <path class="heads" d={map.heads} />
  </svg>
</div>

<style>
  .map {
    height: 20px;
    border-radius: var(--radius-sm);
    background: var(--bg-selected);
    overflow: hidden;
  }
  svg {
    display: block;
    width: 100%;
    height: 100%;
  }
  .loaded {
    fill: var(--accent);
  }
  .still .loaded {
    fill: var(--line-strong);
  }
  .done .loaded {
    fill: var(--status-success);
  }
  .seams,
  .heads {
    fill: none;
    vector-effect: non-scaling-stroke;
  }
  .seams {
    stroke: var(--bg-surface);
    stroke-width: 2px;
  }
  .heads {
    stroke: var(--text-primary);
    stroke-width: 2px;
  }
  @media (forced-colors: active) {
    .map {
      border: var(--hairline) solid CanvasText;
      background: Canvas;
    }
  }
</style>
