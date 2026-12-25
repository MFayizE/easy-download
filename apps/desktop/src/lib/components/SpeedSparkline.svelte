<script lang="ts">
  /**
   * Pure-SVG, zero-dependency live throughput sparkline.
   * Uses brand Cobalt stroke (`--accent`) and flat subtle fill (`--accent-subtle`) — zero gradients.
   */
  let {
    samples,
    width = 88,
    height = 18,
  }: {
    samples: readonly number[];
    width?: number;
    height?: number;
  } = $props();

  const geometry = $derived.by(() => {
    const data = samples.length >= 2 ? samples : [0, ...samples, 0];
    const max = Math.max(1, ...data);
    const pad = 1.5;
    const innerH = Math.max(1, height - pad * 2);
    const stepX = width / Math.max(1, data.length - 1);
    const pts = data.map((v, i) => {
      const x = +(i * stepX).toFixed(1);
      const y = +(pad + innerH * (1 - Math.max(0, v) / max)).toFixed(1);
      return `${x},${y}`;
    });
    const line = `M${pts.join(" L")}`;
    const area = `${line} L${width},${height} L0,${height} Z`;
    return { line, area, active: data.some((v) => v > 0) };
  });
</script>

<svg
  class="sparkline"
  class:active={geometry.active}
  {width}
  {height}
  viewBox={`0 0 ${width} ${height}`}
  aria-hidden="true"
>
  {#if geometry.active}
    <path class="area" d={geometry.area} />
    <path class="line" d={geometry.line} />
  {:else}
    <line class="idle" x1="0" y1={height - 2} x2={width} y2={height - 2} />
  {/if}
</svg>

<style>
  .sparkline {
    display: block;
    flex-shrink: 0;
    overflow: visible;
  }
  .area {
    fill: var(--accent-subtle);
    opacity: 0.7;
  }
  .line {
    fill: none;
    stroke: var(--accent);
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .idle {
    stroke: var(--line-hairline);
    stroke-width: 1;
    stroke-dasharray: 2 2;
  }
</style>
