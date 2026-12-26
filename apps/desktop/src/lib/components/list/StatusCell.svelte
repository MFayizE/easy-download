<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import { shortWork } from "../../checkLabels";
  import { formatPercent, formatStateLabel, stateTone } from "../../format";
  import { isMissing } from "../../rowState";
  import { torrentWork } from "../../torrents";
  import type { DownloadRow, DownloadState } from "../../types";

  /** How far a download is, or what became of it. */
  let {
    row,
    doing,
  }: {
    row: DownloadRow;
    /** What is done with the complete file now. */
    doing?: string | undefined;
  } = $props();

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

  const missing = $derived(isMissing(row));
  const tone = $derived(missing ? "warning" : stateTone(row.state));
  const label = $derived(
    missing
      ? "File missing"
      : (torrentWork(row) ?? formatStateLabel(row.state, row.pauseReason, row.errorCode)),
  );
  const percent = $derived(
    row.totalBytes && PARTLY.includes(row.state)
      ? formatPercent(row.downloadedBytes, row.totalBytes)
      : null,
  );
</script>

{#if doing}
  <span class="state info" title={doing}>
    <Icon name={doing.startsWith("Extract") ? "extract" : "refresh"} size={16} />
    <span class="ellipsis">{shortWork(doing)}</span>
  </span>
{:else if row.state === "Running" && percent !== null}
  <span class="track" aria-hidden="true">
    <span class="fill" style:transform={`scaleX(${percent / 100})`}></span>
  </span>
  <span class="sr-only">{label}</span>
{:else}
  <span class={`state ${tone}`}>
    <Icon name={missing ? "alert" : (ICONS[row.state] ?? "download")} size={16} />
    <span class="ellipsis">{label}</span>
  </span>
{/if}
{#if percent !== null}<span class="num percent">{Math.floor(percent)}%</span>{/if}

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
</style>
