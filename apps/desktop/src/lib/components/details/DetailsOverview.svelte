<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import { describeRecovery } from "../../errorRecovery";
  import { isTorrent } from "../../fileKind";
  import { formatPostproc, formatSignature } from "../../checkLabels";
  import { formatProtocol } from "../../format";
  import { lineNote } from "../../queues";
  import { canCancel } from "../../rowState";
  import { shareNote } from "../../torrents";
  import type { SettingsTarget } from "../../settingsIndex";
  import type {
    DownloadDetailView,
    DownloadDiagnostics,
    DownloadRow,
    FilePresence,
    SlowAction,
  } from "../../types";
  import ReceiptCheck from "../settings/ReceiptCheck.svelte";
  import WhySlow from "../WhySlow.svelte";

  let {
    row,
    detail,
    protocol,
    onResume,
    onCopy,
    onOpenSettings,
    onExportReceipt,
    loadDiagnostics,
  }: {
    row: DownloadRow;
    detail: DownloadDetailView | null;
    protocol: string | undefined;
    onResume: (row: DownloadRow) => void;
    onCopy: (text: string, label: string) => void;
    onOpenSettings?: ((at: SettingsTarget) => void) | undefined;
    onExportReceipt?: ((id: string) => void) | undefined;
    /** Explains the speed; polled while a transfer is on display. */
    loadDiagnostics?: ((id: string) => Promise<DownloadDiagnostics>) | undefined;
  } = $props();

  interface Fact {
    label: string;
    value: string;
    /** Something to compare or to type again, character by character. */
    code?: boolean;
    copy?: boolean;
    bad?: boolean;
  }

  const PRESENCE: Record<FilePresence, string> = {
    NotFinalized: "Not complete yet",
    Present: "In its folder",
    Relocated: "Moved, but found again",
    Missing: "Not found. It was moved or deleted.",
  };

  const recovery = $derived(describeRecovery(row));
  const explainsSpeed = $derived(
    row.state === "Running" || (row.state === "Paused" && row.pauseReason === "metered"),
  );

  const facts = $derived.by((): Fact[] => {
    const found: (Fact | false | "" | null | undefined)[] = [
      { label: "Address", value: row.url, copy: true },
      {
        label: detail?.finalPath ? "Saved as" : "Folder",
        value: detail?.finalPath ?? row.destDir,
        copy: true,
      },
      { label: "File", value: PRESENCE[row.filePresence], bad: row.filePresence === "Missing" },
      { label: "Type", value: row.category },
      lineNote(row).length > 0 && { label: "Speed and order", value: lineNote(row).join(", ") },
      isTorrent(row) && { label: "Shared with others", value: shareNote(row) },
      detail &&
        canCancel(row) &&
        !isTorrent(row) && {
          label: "After a break",
          value: detail.acceptRanges
            ? "Continues where it stopped"
            : "Starts again, because the server cannot continue a download",
        },
      detail?.handoff && { label: "Sent to", value: detail.handoff.remoteLabel },
      detail?.signature && {
        label: "Signature",
        value: formatSignature(detail.signature),
        bad: detail.signature.status === "failed",
      },
      detail?.postprocStatus && {
        label: "After download",
        value: formatPostproc(detail.postprocStatus, detail.postprocMessage),
        bad: detail.postprocStatus === "blocked",
      },
      detail?.errorMessage && { label: "Error", value: detail.errorMessage, bad: true },
    ];
    return found.filter((fact): fact is Fact => !!fact);
  });

  const technical = $derived.by((): Fact[] => {
    const found: (Fact | false | "" | null | undefined)[] = [
      protocol && formatProtocol(protocol) !== "—" && {
        label: "Protocol",
        value: formatProtocol(protocol),
      },
      detail?.motwMechanism && {
        label: "Origin",
        value: `Marked as a file from the internet (${detail.motwMechanism})`,
      },
      detail?.computedBlake3 && {
        label: "BLAKE3",
        value: detail.computedBlake3,
        code: true,
        copy: true,
      },
      detail?.computedSha256 && {
        label: "SHA-256",
        value: detail.computedSha256,
        code: true,
        copy: true,
      },
      detail?.etag && { label: "File version (ETag)", value: detail.etag, code: true },
      detail?.lastModified && { label: "Changed on server", value: detail.lastModified },
    ];
    return found.filter((fact): fact is Fact => !!fact);
  });

  function onSlowAction(action: SlowAction) {
    if (action === "resume_anyway") onResume(row);
    else if (action === "change_schedule") onOpenSettings?.("schedule");
    else if (action === "change_speed_limit") onOpenSettings?.("limit");
  }
</script>

{#snippet list(items: Fact[])}
  <dl>
    {#each items as { label, value, code, copy, bad } (label)}
      <div>
        <dt>{label}</dt>
        <dd class:mono={code} class:bad class:long={copy} title={copy ? value : undefined}>{value}</dd>
        {#if copy}
          <button
            type="button"
            class="btn ghost icon-only small"
            aria-label={`Copy: ${label}`}
            title="Copy"
            onclick={() => onCopy(value, label === "Address" ? "URL" : label)}
          >
            <Icon name="copy" size={16} />
          </button>
        {/if}
      </div>
    {/each}
  </dl>
{/snippet}

{#if recovery}
  <div class="message warn" role="status">
    <strong>{recovery.title}</strong>
    <span>{recovery.text}</span>
    {#if recovery.openSettings && onOpenSettings}
      <button type="button" class="btn small" onclick={() => onOpenSettings("general")}>
        Open settings
      </button>
    {/if}
  </div>
{/if}

{#if explainsSpeed && loadDiagnostics}
  <WhySlow id={row.id} load={loadDiagnostics} onAction={onSlowAction} />
{/if}

{@render list(facts)}

{#if technical.length > 0}
  <details class="advanced">
    <summary>Technical details</summary>
    {@render list(technical)}
  </details>
{/if}

{#if row.state === "Completed" && onExportReceipt}
  <details class="advanced">
    <summary>Receipt</summary>
    <div class="stack">
      <p class="hint">
        Signed by this installation — detects later changes; does not prove origin to third parties
      </p>
      <div class="inline">
        <button type="button" class="btn small" onclick={() => onExportReceipt(row.id)}>
          Export receipt…
        </button>
      </div>
      <ReceiptCheck />
    </div>
  </details>
{/if}

<style>
  .message {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
  }
  .message span {
    color: var(--text-primary);
  }
  .message .btn {
    margin-top: var(--sp-1);
    background: var(--bg-surface);
  }
  /* One column beside the list, two or more below it. */
  dl {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(min(300px, 100%), 1fr));
    column-gap: var(--sp-5);
    margin: 0;
  }
  dl > div {
    display: grid;
    grid-template-columns: 104px minmax(0, 1fr) auto;
    align-items: center;
    column-gap: var(--sp-2);
    min-height: 30px;
  }
  dt {
    color: var(--text-muted);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  dd.long {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono {
    font-size: var(--fs-xs);
  }
  .bad {
    color: var(--status-danger);
  }
</style>
