<script lang="ts">
  import { api } from "./api";
  import Icon from "./brand/Icon.svelte";
  import WhySlow from "./components/WhySlow.svelte";
  import { describeRecovery } from "./errorRecovery";
  import { isTorrent } from "./fileKind";
  import { formatBytes, formatEta, formatSpeed, formatWhen } from "./format";
  import PeersPanel from "./PeersPanel.svelte";
  import { receiptName, saveFile } from "./saveFile";
  import StatusCell from "./StatusCell.svelte";
  import type { Row } from "./types";

  let {
    row,
    canControl,
    onAct,
    onRemove,
    onClose,
  }: {
    row: Row;
    canControl: boolean;
    /** Runs a request, shows what went wrong, and loads the list again. */
    onAct: (run: () => Promise<unknown>, done?: string) => void;
    onRemove: () => void;
    onClose: () => void;
  } = $props();

  const id = $props.id();
  const TABS = [
    ["overview", "Overview"],
    ["peers", "Peers"],
  ] as const;
  let tab = $state<"overview" | "peers">("overview");

  let canPause = $derived(["Queued", "Probing", "Running"].includes(row.state));
  let canResume = $derived(["Paused", "Failed", "AwaitingRefresh"].includes(row.state));
  let canCancel = $derived(!["Completed", "Cancelled", "Failed"].includes(row.state));
  let explainsSpeed = $derived(
    row.state === "Running" || (row.state === "Paused" && row.pause_reason === "metered"),
  );
  let torrent = $derived(isTorrent({ url: row.original_url, category: row.category }));
  let shown = $derived(torrent ? tab : "overview");
  let recovery = $derived(
    describeRecovery({
      state: row.state,
      errorCode: row.error_code,
      errorMessage: row.error_message,
    }),
  );
  let amount = $derived.by(() => {
    const total = row.total_bytes;
    if (row.state === "Completed") return formatBytes(total ?? row.downloaded_bytes);
    return total
      ? `${formatBytes(row.downloaded_bytes)} of ${formatBytes(total)}`
      : formatBytes(row.downloaded_bytes);
  });
  let pace = $derived(
    row.state === "Running" && row.speed_bps > 0
      ? [
          formatSpeed(row.speed_bps),
          row.eta_secs !== null && `${formatEta(row.eta_secs)} left`,
        ]
          .filter(Boolean)
          .join(" · ")
      : "",
  );
  let facts = $derived([
    { name: "Address", value: row.original_url },
    row.final_path
      ? { name: "Saved as", value: row.final_path }
      : { name: "Folder", value: row.dest_dir },
    { name: "Type", value: row.category, word: true },
    { name: "Added", value: formatWhen(row.created_at) },
  ]);

  function switchTab(e: KeyboardEvent) {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    tab = tab === "overview" ? "peers" : "overview";
    document.getElementById(`${id}-${tab}`)?.focus();
  }

  const exportReceipt = () => {
    const { id: download, filename } = row;
    onAct(
      async () => saveFile(await api.receipt(download), receiptName(filename)),
      "Receipt exported.",
    );
  };
</script>

<aside class="detail" aria-label="Download details">
  <header>
    <div class="title">
      <h2 title={row.filename}>{row.filename}</h2>
      <button class="btn ghost icon-only small" type="button" aria-label="Close details" onclick={onClose}>
        <Icon name="close" size={16} />
      </button>
    </div>
    <div class="status"><StatusCell {row} /></div>
    <div class="figures num"><span>{amount}</span>{#if pace}<span>{pace}</span>{/if}</div>
    {#if canControl}
      <div class="buttons">
        {#if canPause}
          <button class="btn small" type="button" onclick={() => onAct(() => api.pause(row.id))}>
            <Icon name="pause" size={16} /> Pause
          </button>
        {/if}
        {#if canResume}
          <button class="btn small primary" type="button" onclick={() => onAct(() => api.resume(row.id))}>
            <Icon name="play" size={16} />
            {row.state === "Failed" ? "Try again" : "Resume"}
          </button>
        {/if}
        {#if row.state === "Queued"}
          <button class="btn small" type="button" onclick={() => onAct(() => api.downloadFirst(row.id), "Next in line.")}>
            <Icon name="chevron-up" size={16} /> Download first
          </button>
        {/if}
        {#if canCancel}
          <button class="btn small" type="button" onclick={() => onAct(() => api.cancel(row.id))}>
            <Icon name="ban" size={16} /> Cancel
          </button>
        {/if}
        <button class="btn small ghost danger remove" type="button" onclick={onRemove}>
          <Icon name="trash" size={16} /> Remove
        </button>
      </div>
    {/if}
  </header>

  {#if torrent}
    <div class="tabs" role="tablist" aria-label="Detail sections" tabindex="-1" onkeydown={switchTab}>
      {#each TABS as [name, label] (name)}
        <button
          type="button"
          role="tab"
          id={`${id}-${name}`}
          aria-selected={shown === name}
          aria-controls={`${id}-panel`}
          tabindex={shown === name ? 0 : -1}
          onclick={() => (tab = name)}
        >
          {label}
        </button>
      {/each}
    </div>
  {/if}

  <div
    class="body"
    id={`${id}-panel`}
    role={torrent ? "tabpanel" : undefined}
    aria-labelledby={torrent ? `${id}-${shown}` : undefined}
  >
    {#if shown === "peers"}
      <PeersPanel id={row.id} />
    {:else}
      {#if recovery}
        <div class="message warn">
          <strong>{recovery.title}</strong>
          <span>{recovery.text}</span>
        </div>
      {/if}
      {#if explainsSpeed}<WhySlow id={row.id} load={api.diagnostics} />{/if}
      <dl class="facts">
        {#each facts as { name, value, word } (name)}
          <dt>{name}</dt>
          <dd class:word>{value}</dd>
        {/each}
        {#if row.error_message || row.error_code}
          <dt>Error</dt>
          <dd class="bad">{row.error_message ?? row.error_code}</dd>
        {/if}
      </dl>
      {#if row.state === "Completed"}
        <div class="receipt">
          <button class="btn small" type="button" onclick={exportReceipt}>
            <Icon name="shield-check" size={16} /> Export receipt
          </button>
          <span class="hint">
            Signed by this installation — detects later changes; does not prove origin to third parties
          </span>
        </div>
      {/if}
    {/if}
  </div>
</aside>

<style>
  .detail {
    display: flex;
    flex: none;
    flex-direction: column;
    width: var(--panel-w);
    max-width: 45%;
    border-left: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    font-size: var(--fs-sm);
  }
  header {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-4);
  }
  .title {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-2);
  }
  h2 {
    display: -webkit-box;
    flex: 1;
    margin: 0;
    padding: 3px 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-bold);
    line-height: 20px;
    overflow: hidden;
    overflow-wrap: anywhere;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  .status,
  .figures {
    display: flex;
    align-items: center;
    gap: 2px var(--sp-4);
    color: var(--text-secondary);
  }
  .status {
    gap: var(--sp-2);
  }
  .figures {
    flex-wrap: wrap;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  /* The others come and go with the state. This one must not move under the pointer. */
  .remove {
    margin-left: auto;
  }
  .tabs {
    display: flex;
    flex: none;
    gap: var(--sp-4);
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .tabs button {
    height: var(--control-h);
    padding: 0;
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  .tabs [aria-selected="true"] {
    border-bottom-color: var(--accent);
    color: var(--text-primary);
  }
  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--sp-3);
    min-height: 0;
    padding: var(--sp-3) var(--sp-4) var(--sp-4);
    overflow: auto;
  }
  .message {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .message span {
    color: var(--text-primary);
  }
  .word::first-letter {
    text-transform: uppercase;
  }
  .bad {
    color: var(--status-danger);
  }
  .receipt {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
    padding-top: var(--sp-3);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  /* No room beside the list: the details come up from below. */
  @media (max-width: 979px) {
    .detail {
      width: auto;
      max-width: none;
      max-height: 58%;
      border-top: var(--hairline) solid var(--line-hairline);
      border-left: 0;
    }
  }
  @media (max-width: 719px) {
    header {
      padding-bottom: var(--sp-2);
    }
    .buttons .btn:not(:only-child) {
      flex: 1;
    }
  }
</style>
