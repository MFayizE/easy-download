<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import { formatPostproc, needsAttention, shortWork } from "../../checkLabels";
  import { describeRecovery } from "../../errorRecovery";
  import { fileIcon, isTorrent } from "../../fileKind";
  import {
    formatBytes,
    formatEta,
    formatPercent,
    formatSpeed,
    formatStateLabel,
    stateTone,
  } from "../../format";
  import { canCancel, canOpen, canPause, canResume } from "../../rowState";
  import { torrentWork } from "../../torrents";
  import type { ProgressEntry, SegmentProgressView, SegmentViewDto } from "../../types";
  import StatusCell from "../list/StatusCell.svelte";
  import Connections from "./Connections.svelte";
  import FileMap from "./FileMap.svelte";

  export type CardAction = "pause" | "resume" | "cancel" | "open" | "reveal" | "close" | "downdeck";

  /** One download in the progress window: all about it, or one line when others are there, too. */
  let {
    entry,
    segments,
    workers = 0,
    doing,
    open,
    details,
    busy,
    onOpen,
    onDetails,
    onAction,
  }: {
    entry: ProgressEntry;
    segments: readonly (SegmentProgressView | SegmentViewDto)[];
    /** The connections that load now. */
    workers?: number | undefined;
    /** What is done with the complete file now. */
    doing?: string | undefined;
    open: boolean;
    details: boolean;
    busy: boolean;
    onOpen: () => void;
    onDetails: () => void;
    onAction: (action: CardAction) => void;
  } = $props();

  const uid = $props.id();
  const row = $derived(entry.row);
  const complete = $derived(row.state === "Completed");
  const running = $derived(row.state === "Running");
  const total = $derived(row.totalBytes);
  const percent = $derived(total ? Math.floor(formatPercent(row.downloadedBytes, total)) : null);
  const recovery = $derived(describeRecovery(row));
  /** What became of the checks and of the extracting. */
  const result = $derived(
    complete && !doing && entry.postprocStatus
      ? formatPostproc(entry.postprocStatus, entry.postprocMessage)
      : "",
  );
  const attention = $derived(result !== "" && needsAttention(entry.postprocStatus));
  const site = $derived.by(() => {
    if (isTorrent(row)) return "Torrent";
    try {
      return new URL(row.url).hostname;
    } catch {
      return "";
    }
  });

  const label = $derived(formatStateLabel(row.state, row.pauseReason, row.errorCode));
  /** The one thing to know: how far it is, or what became of it. */
  const headline = $derived.by(() => {
    if (doing) return shortWork(doing);
    if (complete) return "Complete";
    if (torrentWork(row)) return torrentWork(row);
    if (running && percent !== null) return `${percent}%`;
    if (running) return row.downloadedBytes > 0 ? "Downloading" : "Starting…";
    return percent !== null && row.state === "Paused" ? `${label} at ${percent}%` : label;
  });
  const pace = $derived.by(() => {
    if (complete) return formatBytes(total ?? row.downloadedBytes);
    if (!running || !row.speedBps) return "";
    return [formatSpeed(row.speedBps), row.etaSecs != null && `${formatEta(row.etaSecs)} left`]
      .filter(Boolean)
      .join(" · ");
  });
  const amount = $derived(
    total
      ? `${formatBytes(row.downloadedBytes)} of ${formatBytes(total)}`
      : row.downloadedBytes > 0
        ? `${formatBytes(row.downloadedBytes)}, size not known`
        : "",
  );
  const restarts = $derived(
    canCancel(row) && !isTorrent(row) && row.downloadedBytes > 0 && !entry.acceptRanges,
  );

  interface Button {
    action: CardAction;
    label: string;
    icon?: IconName;
    look?: "primary" | "ghost";
  }
  /** The next step stands on the right. */
  const buttons = $derived.by((): Button[] => {
    if (complete) {
      const list: Button[] = [{ action: "close", label: "Close", look: "ghost" }];
      if (canOpen(row)) {
        list.push({ action: "reveal", label: "Show in folder", icon: "folder" });
        list.push({ action: "open", label: "Open", icon: "external", look: "primary" });
      }
      return list;
    }
    const list: Button[] = [{ action: "cancel", label: "Cancel download", look: "ghost" }];
    if (row.state === "AwaitingRefresh") {
      list.push({ action: "downdeck", label: "Open Downdeck", look: "primary" });
    } else if (canResume(row)) {
      const again = row.state === "Failed" ? "Try again" : "Resume";
      const text = row.pauseReason === "metered" ? "Resume anyway" : again;
      list.push({ action: "resume", label: text, icon: "play", look: "primary" });
    } else if (canPause(row)) {
      list.push({ action: "pause", label: "Pause", icon: "pause" });
    }
    return list;
  });
</script>

<article class:open aria-label={row.filename}>
  {#if open}
    <header>
      <span class="kind"><Icon name={fileIcon(row)} size={20} /></span>
      <div class="name">
        <h2 class="ellipsis" title={row.filename}>{row.filename}</h2>
        {#if site}<p class="hint ellipsis">{site}</p>{/if}
      </div>
    </header>

    <div class="progress">
      <div class="line">
        <strong class={doing ? "info" : complete || running ? "" : stateTone(row.state)}>
          {#if complete && !doing}<span class="ok"><Icon name="check" size={16} /></span>{/if}
          {headline}
        </strong>
        <span class="pace">{pace}</span>
      </div>
      {#if total}
        <FileMap
          {segments}
          downloadedBytes={row.downloadedBytes}
          totalBytes={total}
          tone={complete ? "done" : canPause(row) ? "running" : "still"}
        />
      {/if}
      <div class="line hint">
        {#if complete}
          <span class="ellipsis" title={row.destDir}>In {row.destDir}</span>
        {:else}
          <span class="amount">{amount}</span>
          <button
            type="button"
            class="disclosure"
            aria-expanded={details}
            aria-controls={`${uid}-details`}
            onclick={onDetails}
          >
            {running && workers > 1 ? `${workers} connections` : "Details"}
            <Icon name={details ? "chevron-up" : "chevron-down"} size={16} />
          </button>
        {/if}
      </div>
    </div>

    {#if details && !complete}
      <div class="details" id={`${uid}-details`}>
        <dl class="facts">
          <dt>Saved in</dt>
          <dd>{row.destDir}</dd>
          {#if !isTorrent(row) && row.downloadedBytes > 0}
            <dt>After a pause</dt>
            <dd>
              {restarts
                ? "Starts again, because the server cannot continue a download"
                : "Continues where it stopped"}
            </dd>
          {/if}
        </dl>
        <Connections {segments} totalBytes={total} />
      </div>
    {/if}

    {#if attention}
      <p class="message warn" role="status">{result}</p>
    {:else if entry.postprocStatus === "extracted" && result}
      <p class="hint result">{result}</p>
    {/if}
    {#if recovery && !complete}
      <div class="message warn" role="status">
        <strong>{recovery.title}</strong>
        <span>{recovery.text}</span>
      </div>
    {/if}

    <div class="actions">
      {#if restarts && canPause(row)}
        <span class="hint note">Starts again from 0 after a pause</span>
      {/if}
      {#each buttons as { action, label: text, icon, look } (action)}
        <button
          type="button"
          class={`btn ${look ?? ""}`}
          disabled={busy}
          onclick={() => onAction(action)}
        >
          {#if icon}<Icon name={icon} size={16} />{/if}
          {text}
        </button>
      {/each}
    </div>
  {:else}
    <button type="button" class="short" aria-expanded="false" onclick={onOpen}>
      <span class="kind"><Icon name={fileIcon(row)} size={16} /></span>
      <span class="ellipsis" title={row.filename}>{row.filename}</span>
      <span class="status"><StatusCell {row} {doing} /></span>
    </button>
  {/if}
</article>

<style>
  article {
    border-top: var(--hairline) solid var(--line-hairline);
  }
  article:first-child {
    border-top: 0;
  }
  .open {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    padding: 18px 20px var(--sp-4);
  }
  header {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-3);
  }
  .kind {
    display: flex;
    flex: none;
    color: var(--text-muted);
  }
  .name {
    min-width: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-bold);
    line-height: 20px;
  }
  .progress {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .line {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    min-width: 0;
    font-variant-numeric: tabular-nums;
  }
  .line strong {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
    line-height: 20px;
  }
  .ok {
    display: flex;
    color: var(--status-success);
  }
  .danger {
    color: var(--status-danger);
  }
  .warning {
    color: var(--status-warning);
  }
  .pace {
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
  }
  .disclosure {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    min-height: 24px;
    margin: 0 -4px 0 auto;
    padding: 0 2px 0 6px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  .disclosure:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
  .details {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding-top: var(--sp-3);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .message {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .message span {
    color: var(--text-primary);
  }
  .result {
    margin: -10px 0 0;
  }
  .note {
    margin-right: auto;
  }
  .short {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) 150px;
    align-items: center;
    gap: var(--sp-3);
    width: 100%;
    height: 40px;
    padding: 0 20px 0 22px;
    border: 0;
    background: transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    text-align: left;
    cursor: pointer;
  }
  .short:hover {
    background: var(--bg-hover);
  }
  .short:focus-visible {
    outline-offset: -2px;
  }
  .status {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    font-weight: var(--fw-medium);
  }
</style>
