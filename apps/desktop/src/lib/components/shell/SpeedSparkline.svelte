<script lang="ts">
  /** The speed of the last `slots` seconds, as a line on a flat fill that grows from the right. It
   *  takes its colour from `--spark`. */
  let {
    samples,
    width = 88,
    height = 18,
    slots = 60,
  }: {
    samples: readonly number[];
    width?: number;
    height?: number;
    slots?: number;
  } = $props();

  const geometry = $derived.by(() => {
    const data = [0, ...samples].slice(-slots);
    const max = Math.max(1, ...data);
    const pad = 1.5;
    const innerH = Math.max(1, height - pad * 2);
    const stepX = width / (slots - 1);
    const left = +(width - (data.length - 1) * stepX).toFixed(1);
    const pts = data.map((v, i) => {
      const x = +(left + i * stepX).toFixed(1);
      const y = +(pad + innerH * (1 - Math.max(0, v) / max)).toFixed(1);
      return `${x},${y}`;
    });
    const line = `M${pts.join(" L")}`;
    const area = `${line} L${width},${height} L${left},${height} Z`;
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
    color: var(--spark, var(--accent));
    overflow: visible;
  }
  .area {
    fill: currentColor;
    opacity: 0.2;
  }
  .line {
    fill: none;
    stroke: currentColor;
    stroke-width: 1.5;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .idle {
    stroke: currentColor;
    stroke-width: 1.5;
    opacity: 0.4;
  }
</style>
