<script lang="ts">
  import Icon from "./brand/Icon.svelte";
  import type { IconName } from "./brand/icons";
  import { formatPercent, formatStateLabel, stateTone } from "./format";
  import type { DownloadState, Row } from "./types";

  /** How far a download is, or what became of it. */
  let { row }: { row: Row } = $props();

  const ICONS: Partial<Record<DownloadState, IconName>> = {
    Completed: "check",
    Paused: "pause",
    Queued: "clock",
    AwaitingRefresh: "refresh",
    Failed: "alert",
    Cancelled: "ban",
  };
  /** In these states a part of the file is there, or a part of the work is done. */
  const PARTLY: readonly DownloadState[] = ["Running", "Verifying", "Finalizing", "Paused"];

  let label = $derived(formatStateLabel(row.state, row.pause_reason, row.error_code));
  let percent = $derived(
    row.total_bytes && PARTLY.includes(row.state)
      ? formatPercent(row.downloaded_bytes, row.total_bytes)
      : null,
  );
</script>

{#if row.state === "Running" && percent !== null}
  <span class="track" aria-hidden="true">
    <span class="fill" style:transform={`scaleX(${percent / 100})`}></span>
  </span>
  <span class="sr-only">{label}</span>
{:else}
  <span class={`state ${stateTone(row.state)}`}>
    <Icon name={ICONS[row.state] ?? "download"} size={16} />
    <span class="ellipsis">{label}</span>
  </span>
{/if}
{#if percent !== null}<span class="num percent">{Math.round(percent)}%</span>{/if}

<style>
  .track {
    flex: 1;
    height: 4px;
    border-radius: 2px;
    background: var(--track, var(--bg-selected));
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--accent);
    transform-origin: left center;
  }
  .percent {
    min-width: 34px;
    color: var(--text-secondary);
  }
  .state {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    min-width: 0;
    color: var(--text-secondary);
  }
  .state > :global(.icon) {
    color: var(--text-muted);
  }
  .success > :global(.icon) {
    color: var(--status-success);
  }
  .info > :global(.icon) {
    color: var(--accent);
  }
  .warning,
  .warning > :global(.icon) {
    color: var(--status-warning);
  }
  .danger,
  .danger > :global(.icon) {
    color: var(--status-danger);
  }
  @media (forced-colors: active) {
    .track {
      border: 1px solid CanvasText;
    }
    .fill {
      background: Highlight;
      forced-color-adjust: none;
    }
  }
</style>
