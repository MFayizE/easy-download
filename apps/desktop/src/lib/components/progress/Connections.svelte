<script lang="ts">
  import { formatBytes, formatSpeed } from "../../format";
  import { buildSegmentLayout } from "../../segmentGeometry";
  import type { SegmentProgressView, SegmentViewDto } from "../../types";

  /** What each connection loads now. The parts that are complete are left out. */
  let {
    segments,
    totalBytes,
  }: {
    segments: readonly (SegmentProgressView | SegmentViewDto)[];
    totalBytes: number | null;
  } = $props();

  const open = $derived(
    buildSegmentLayout(segments, totalBytes).filter((part) => part.cursor < part.end),
  );
</script>

{#if open.length > 0}
  <!-- The keyboard can scroll it. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div class="scroll" role="region" aria-label="Connections" tabindex="0">
    <table>
      <thead>
        <tr>
          <th>Starts at</th>
          <th class="wide">Loaded</th>
          <th class="num">Speed</th>
        </tr>
      </thead>
      <tbody>
        {#each open as part (`${part.id}-${part.lane}`)}
          <tr>
            <td class="tabular">{formatBytes(part.start)}</td>
            <td class="wide">
              <span class="loaded">
                <span class="track" aria-hidden="true">
                  <span class="fill" style:transform={`scaleX(${part.verifiedPct / 100})`}></span>
                </span>
                <span class="tabular">
                  {formatBytes(part.cursor - part.start)} of {formatBytes(part.end - part.start)}
                </span>
              </span>
            </td>
            <td class="num">{part.bps > 0 ? formatSpeed(part.bps) : "waits"}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  .scroll {
    /* The heading and the eight connections that a download has without other settings. */
    max-height: 198px;
    overflow-y: auto;
  }
  .scroll:focus-visible {
    outline-offset: -2px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-xs);
  }
  th,
  td {
    height: 22px;
    padding: 0;
    text-align: left;
    white-space: nowrap;
  }
  th {
    position: sticky;
    top: 0;
    background: var(--bg-surface);
    color: var(--text-muted);
    font-weight: var(--fw-semibold);
  }
  .wide {
    width: 100%;
    padding: 0 var(--sp-4);
  }
  .num {
    text-align: right;
  }
  .tabular {
    font-variant-numeric: tabular-nums;
  }
  .loaded {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
  }
  .track {
    flex: 1;
    height: 4px;
    border-radius: 2px;
    background: var(--bg-selected);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transform-origin: left center;
  }
  @media (forced-colors: active) {
    .track {
      background: GrayText;
    }
  }
</style>
