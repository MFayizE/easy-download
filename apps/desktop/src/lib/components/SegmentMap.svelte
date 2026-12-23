<script lang="ts">
  import { formatBytes, formatSpeed } from "../format";
  import {
    buildSegmentLayout,
    computePreviewZones,
    shouldUseCanvas,
    type NormalizedSegment,
  } from "../segmentGeometry";
  import type { SegmentProgressView, SegmentViewDto } from "../types";

  let {
    segments,
    totalBytes,
    headTailPreview = false,
    selectedSegmentId = null,
    onSelectSegment,
    onCopyRange,
  }: {
    segments: readonly (SegmentProgressView | SegmentViewDto)[];
    totalBytes: number | null;
    headTailPreview?: boolean;
    selectedSegmentId?: number | null;
    onSelectSegment?: (id: number) => void;
    onCopyRange?: (range: string) => void;
  } = $props();

  let layout = $derived(buildSegmentLayout(segments, totalBytes));
  let useCanvas = $derived(shouldUseCanvas(layout.length));
  let hasHedgeLane = $derived(layout.some((s) => s.lane === 1));
  let previewZones = $derived(computePreviewZones(totalBytes, headTailPreview));
  let svgHeight = $derived(hasHedgeLane ? 54 : 30);

  let canvasEl = $state<HTMLCanvasElement | null>(null);
  let hoveredId = $state<number | null>(null);

  function cssVar(name: string, fallback: string): string {
    if (typeof window === "undefined") return fallback;
    const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return v || fallback;
  }

  function drawCanvas(bars: NormalizedSegment[]) {
    const el = canvasEl;
    if (!el) return;
    const width = Math.max(300, Math.floor(el.clientWidth || 600));
    const height = svgHeight;
    const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
    el.width = Math.round(width * dpr);
    el.height = Math.round(height * dpr);
    const ctx = el.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const bgSubtle = cssVar("--bg-subtle", "#edf2fc");
    const accent = cssVar("--accent", "#1f5fd1");
    const success = cssVar("--status-success", "#0f7050");
    const info = cssVar("--status-info", "#184db0");
    const lineStrong = cssVar("--line-strong", "#73839e");

    ctx.fillStyle = bgSubtle;
    ctx.fillRect(0, 0, width, height);

    // Diagonal hatch pattern for active in-flight bytes.
    const hatchCanvas = document.createElement("canvas");
    hatchCanvas.width = 6;
    hatchCanvas.height = 6;
    const hctx = hatchCanvas.getContext("2d");
    if (hctx) {
      hctx.fillStyle = bgSubtle;
      hctx.fillRect(0, 0, 6, 6);
      hctx.strokeStyle = accent;
      hctx.lineWidth = 1;
      hctx.beginPath();
      hctx.moveTo(0, 6);
      hctx.lineTo(6, 0);
      hctx.stroke();
    }
    const hatch = ctx.createPattern(hatchCanvas, "repeat");

    for (const seg of bars) {
      const x = (seg.leftPct / 100) * width + 0.5;
      const w = Math.max(1, (seg.widthPct / 100) * width - 1);
      const y = seg.lane === 1 ? 30 : 4;
      const h = 20;

      if (seg.state === "Active" && hatch) {
        ctx.fillStyle = hatch;
        ctx.fillRect(x, y, w, h);
      } else {
        ctx.fillStyle = bgSubtle;
        ctx.fillRect(x, y, w, h);
      }

      const filledW = (w * seg.verifiedPct) / 100;
      if (filledW > 0) {
        ctx.fillStyle = seg.state === "Done" ? success : accent;
        ctx.fillRect(x, y, filledW, h);
      }

      // 2px solid 1 MiB verified boundary marker.
      const markerX = (seg.verifiedBoundaryPct / 100) * width;
      ctx.fillStyle = seg.id === selectedSegmentId || seg.id === hoveredId ? lineStrong : success;
      ctx.fillRect(markerX - 1, y, 2, h);

      ctx.strokeStyle = seg.id === selectedSegmentId ? info : lineStrong;
      ctx.lineWidth = seg.id === selectedSegmentId ? 1.5 : 0.75;
      ctx.strokeRect(x, y, w, h);
    }

    if (previewZones.length > 0) {
      ctx.save();
      ctx.strokeStyle = info;
      ctx.lineWidth = 1;
      ctx.setLineDash([4, 3]);
      for (const z of previewZones) {
        const zx = (z.leftPct / 100) * width;
        const zw = Math.max(2, (z.widthPct / 100) * width);
        ctx.strokeRect(zx + 0.5, 2.5, zw - 1, height - 5);
      }
      ctx.restore();
    }
  }

  $effect(() => {
    if (useCanvas) {
      drawCanvas(layout);
    }
  });

  function handleCanvasClick(e: MouseEvent) {
    const el = canvasEl;
    if (!el || layout.length === 0) return;
    const rect = el.getBoundingClientRect();
    const pct = ((e.clientX - rect.left) / Math.max(1, rect.width)) * 100;
    const hit = layout.find((s) => pct >= s.leftPct && pct <= s.leftPct + s.widthPct);
    if (hit) onSelectSegment?.(hit.id);
  }

  function handleKeydown(e: KeyboardEvent) {
    if (layout.length === 0) return;
    const curIdx = layout.findIndex((s) => s.id === (selectedSegmentId ?? hoveredId));
    if (e.key === "ArrowRight") {
      e.preventDefault();
      const next = layout[Math.min(layout.length - 1, curIdx < 0 ? 0 : curIdx + 1)];
      if (next) {
        hoveredId = next.id;
        onSelectSegment?.(next.id);
      }
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      const prev = layout[Math.max(0, curIdx <= 0 ? 0 : curIdx - 1)];
      if (prev) {
        hoveredId = prev.id;
        onSelectSegment?.(prev.id);
      }
    } else if (e.key === "Enter") {
      const targetId = hoveredId ?? selectedSegmentId;
      const hit = layout.find((s) => s.id === targetId);
      if (hit) {
        e.preventDefault();
        onSelectSegment?.(hit.id);
        onCopyRange?.(`[${hit.start}, ${hit.end})`);
      }
    }
  }
</script>

<div class="seg-map-wrap">
  <div class="seg-visual" aria-hidden="true">
    {#if layout.length === 0}
      <div class="seg-empty">No segment ranges allocated yet.</div>
    {:else if useCanvas}
      <canvas
        bind:this={canvasEl}
        class="seg-canvas"
        style={`height:${svgHeight}px;`}
        onclick={handleCanvasClick}
      ></canvas>
    {:else}
      <svg
        class="seg-svg"
        viewBox={`0 0 1000 ${svgHeight}`}
        preserveAspectRatio="none"
        style={`height:${svgHeight}px;`}
      >
        <defs>
          <pattern
            id="seg-hatch"
            width="6"
            height="6"
            patternUnits="userSpaceOnUse"
            patternTransform="rotate(45)"
          >
            <line x1="0" y1="0" x2="0" y2="6" class="hatch-line" stroke-width="2" />
          </pattern>
        </defs>

        {#each layout as seg (seg.id + "-" + seg.lane)}
          {@const x = (seg.leftPct / 100) * 1000}
          {@const w = Math.max(2, (seg.widthPct / 100) * 1000 - 1)}
          {@const y = seg.lane === 1 ? 30 : 4}
          {@const fw = (w * seg.verifiedPct) / 100}
          {@const mx = (seg.verifiedBoundaryPct / 100) * 1000}
          {@const isSelected = seg.id === selectedSegmentId || seg.id === hoveredId}
          <g
            role="button"
            tabindex="-1"
            aria-label={`Segment ${seg.id}: ${formatBytes(seg.start)} to ${formatBytes(seg.end)}, ${Math.round(seg.verifiedPct)}%`}
            onclick={() => onSelectSegment?.(seg.id)}
            onmouseenter={() => (hoveredId = seg.id)}
            onmouseleave={() => (hoveredId = null)}
            onkeydown={() => {}}
          >
            <rect
              {x}
              {y}
              width={w}
              height="20"
              class="seg-track"
              class:inflight={seg.state === "Active"}
              class:selected={isSelected}
              fill={seg.state === "Active" ? "url(#seg-hatch)" : undefined}
            />
            {#if fw > 0}
              <rect
                {x}
                {y}
                width={fw}
                height="20"
                class="seg-fill"
                class:done={seg.state === "Done"}
              />
            {/if}
            <line
              x1={mx}
              x2={mx}
              y1={y}
              y2={y + 20}
              class="seg-cursor"
              stroke-width="2"
            />
          </g>
        {/each}

        {#each previewZones as z (z.label)}
          <rect
            x={(z.leftPct / 100) * 1000}
            y="2"
            width={Math.max(4, (z.widthPct / 100) * 1000)}
            height={svgHeight - 4}
            class="preview-zone"
          />
        {/each}
      </svg>
    {/if}
  </div>

  {#if layout.length > 0}
    <div class="seg-table-wrap">
      <table class="seg-table" aria-label="Segments table">
        <thead>
          <tr>
            <th>#</th>
            <th>Range</th>
            <th>Verified</th>
            <th>Lane</th>
            <th>Speed</th>
            <th>State</th>
          </tr>
        </thead>
        <tbody>
          {#each layout as seg (seg.id + "-row-" + seg.lane)}
            <tr
              class:selected={seg.id === selectedSegmentId || seg.id === hoveredId}
              tabindex="0"
              aria-selected={seg.id === selectedSegmentId}
              onclick={() => onSelectSegment?.(seg.id)}
              onmouseenter={() => (hoveredId = seg.id)}
              onmouseleave={() => (hoveredId = null)}
              onkeydown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  onSelectSegment?.(seg.id);
                  onCopyRange?.(`[${seg.start}, ${seg.end})`);
                } else {
                  handleKeydown(e);
                }
              }}
            >
              <td class="num">{seg.id}</td>
              <td class="mono">{formatBytes(seg.start)}–{formatBytes(seg.end)}</td>
              <td class="num">{Math.round(seg.verifiedPct)}%</td>
              <td class="mono">{seg.isHedge ? "hedge" : "primary"}</td>
              <td class="num">{formatSpeed(seg.bps)}</td>
              <td>{seg.state}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>

<style>
  .seg-map-wrap {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .seg-visual {
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    padding: 4px;
    outline: none;
  }
  .seg-visual:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 1px;
  }
  .seg-svg,
  .seg-canvas {
    display: block;
    width: 100%;
    cursor: pointer;
  }
  .hatch-line {
    stroke: var(--accent);
    stroke-opacity: 0.25;
  }
  .seg-track {
    fill: var(--bg-subtle);
    stroke: var(--line-strong);
    stroke-width: 1;
  }
  .seg-track.selected {
    stroke: var(--status-info);
    stroke-width: 2;
  }
  .seg-fill {
    fill: var(--accent);
  }
  .seg-fill.done {
    fill: var(--status-success);
  }
  .seg-cursor {
    stroke: var(--status-success);
  }
  .preview-zone {
    fill: none;
    stroke: var(--status-info);
    stroke-width: 1.5;
    stroke-dasharray: 4 3;
    pointer-events: none;
  }
  .seg-empty {
    font-size: var(--fs-xs);
    color: var(--text-muted);
    padding: var(--sp-2);
  }
  .seg-table-wrap {
    max-height: 140px;
    overflow: auto;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
  }
  .seg-table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-xs);
  }
  .seg-table th,
  .seg-table td {
    padding: 3px var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
    text-align: left;
  }
  .seg-table th {
    position: sticky;
    top: 0;
    background: var(--bg-subtle);
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
  }
  .seg-table tr.selected {
    background: var(--bg-selected);
  }
  .seg-table tr {
    cursor: pointer;
  }
  .mono {
    font-family: var(--font-mono);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
