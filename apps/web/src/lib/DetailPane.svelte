<script lang="ts">
  import { api } from "./api";
  import Icon from "./brand/Icon.svelte";
  import WhySlow from "./components/WhySlow.svelte";
  import { isTorrent } from "./fileKind";
  import { formatBytes, formatEta, formatSpeed, formatStateLabel, stateTone } from "./format";
  import PeersPanel from "./PeersPanel.svelte";
  import { receiptName, saveFile } from "./saveFile";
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
  let tab = $state<"overview" | "peers">("overview");

  let canPause = $derived(["Queued", "Probing", "Running"].includes(row.state));
  let canResume = $derived(["Paused", "Failed", "AwaitingRefresh"].includes(row.state));
  let canCancel = $derived(!["Completed", "Cancelled", "Failed"].includes(row.state));
  let explainsSpeed = $derived(row.state === "Running" || (row.state === "Paused" && row.pause_reason === "metered"));
  let torrent = $derived(isTorrent({ url: row.original_url, category: row.category }));
  let shown = $derived(torrent ? tab : "overview");

  function switchTab(e: KeyboardEvent) {
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    tab = tab === "overview" ? "peers" : "overview";
    document.getElementById(`${id}-${tab}`)?.focus();
  }

  const exportReceipt = () => {
    const { id: download, filename } = row;
    onAct(async () => saveFile(await api.receipt(download), receiptName(filename)), "Receipt exported.");
  };
</script>

<aside class="detail" aria-label="Download details">
  <div class="head">
    <strong class="name ellipsis" title={row.filename}>{row.filename}</strong>
    <span class={`state ${stateTone(row.state)}`}>{formatStateLabel(row.state, row.pause_reason)}</span>
    <button class="btn ghost icon-only close" type="button" aria-label="Close details" onclick={onClose}><Icon name="close" size={16} /></button>
    {#if canControl}
      <div class="buttons">
        {#if canPause}
          <button class="btn" type="button" onclick={() => onAct(() => api.pause(row.id))}><Icon name="pause" size={16} /> Pause</button>
        {/if}
        {#if canResume}
          <button class="btn" type="button" onclick={() => onAct(() => api.resume(row.id))}><Icon name="play" size={16} /> Resume</button>
        {/if}
        {#if canCancel}
          <button class="btn" type="button" onclick={() => onAct(() => api.cancel(row.id))}><Icon name="ban" size={16} /> Cancel</button>
        {/if}
        <button class="btn ghost danger" type="button" onclick={onRemove}><Icon name="trash" size={16} /> Remove</button>
      </div>
    {/if}
  </div>
  {#if torrent}
    <div class="tabs" role="tablist" aria-label="Detail sections" tabindex="-1" onkeydown={switchTab}>
      {#each [["overview", "Overview"], ["peers", "Peers"]] as const as [name, label] (name)}
        <button
          type="button"
          role="tab"
          id={`${id}-${name}`}
          class="tab"
          class:active={shown === name}
          aria-selected={shown === name}
          aria-controls={`${id}-panel`}
          tabindex={shown === name ? 0 : -1}
          onclick={() => (tab = name)}>{label}</button
        >
      {/each}
    </div>
  {/if}
  <div class="body" id={`${id}-panel`} role={torrent ? "tabpanel" : undefined} aria-labelledby={torrent ? `${id}-${shown}` : undefined}>
    {#if shown === "overview"}
      {#if explainsSpeed}
        <WhySlow id={row.id} load={api.diagnostics} />
      {/if}
      <dl>
        <dt>Progress</dt>
        <dd class="figures">{formatBytes(row.downloaded_bytes)} of {formatBytes(row.total_bytes ?? null)}</dd>
        {#if row.state === "Running"}
          <dt>Speed</dt>
          <dd class="figures">{formatSpeed(row.speed_bps)}</dd>
          <dt>Time left</dt>
          <dd class="figures">{formatEta(row.eta_secs)}</dd>
        {/if}
        <dt>Address</dt>
        <dd class="mono ellipsis" title={row.original_url}>{row.original_url}</dd>
        <dt>{row.final_path ? "File" : "Folder"}</dt>
        <dd class="mono ellipsis" title={row.final_path ?? row.dest_dir}>{row.final_path ?? row.dest_dir}</dd>
        <dt>Category</dt>
        <dd class="category">{row.category}</dd>
        {#if row.error_code}
          <dt>Error</dt>
          <dd class="error">{row.error_code}</dd>
        {/if}
        {#if row.state === "Completed"}
          <dt>Receipt</dt>
          <dd class="receipt">
            <button class="btn small" type="button" onclick={exportReceipt}><Icon name="shield-check" size={16} /> Export receipt</button>
            <span class="hint">Signed by this installation — detects later changes; does not prove origin to third parties</span>
          </dd>
        {/if}
      </dl>
    {:else}
      <PeersPanel id={row.id} />
    {/if}
  </div>
</aside>

<style>
  .detail {
    flex-shrink: 0;
    height: 264px;
    display: flex;
    flex-direction: column;
    background: var(--bg-surface);
    border-top: var(--hairline) solid var(--line-strong);
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
  }
  .name {
    min-width: 0;
    max-width: 60ch;
    font-weight: var(--fw-semibold);
  }
  .state {
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
  .state.success {
    color: var(--status-success);
  }
  .state.danger {
    color: var(--status-danger);
  }
  .state.warning {
    color: var(--status-warning);
  }
  .state.info {
    color: var(--status-info);
  }
  .state.muted {
    color: var(--text-muted);
  }
  .close {
    order: 1;
  }
  .buttons {
    display: flex;
    flex-shrink: 0;
    gap: var(--sp-2);
    margin-left: auto;
  }
  .head > .close:last-child {
    margin-left: auto;
  }
  .tabs {
    display: flex;
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .tab {
    min-height: 32px;
    padding: 0 var(--sp-3);
    background: none;
    border: 0;
    border-bottom: 2px solid transparent;
    cursor: pointer;
  }
  .tab.active {
    border-bottom-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--sp-1) var(--sp-3) var(--sp-3);
    font-size: var(--fs-sm);
  }
  .tabs + .body {
    padding-top: var(--sp-3);
  }
  dl {
    display: grid;
    grid-template-columns: 88px minmax(0, 1fr);
    gap: 6px var(--sp-3);
    margin: 0;
  }
  dt {
    color: var(--text-secondary);
  }
  dd {
    margin: 0;
    min-width: 0;
  }
  .figures {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }
  .category {
    text-transform: capitalize;
  }
  .error {
    color: var(--status-danger);
  }
  .receipt {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) var(--sp-2);
  }
  @media (max-width: 719px), (pointer: coarse) {
    .tab {
      min-height: 40px;
    }
  }
  @media (max-width: 719px) {
    .detail {
      height: auto;
      max-height: 58%;
    }
    .head {
      flex-wrap: wrap;
    }
    .name {
      flex: 1;
    }
    .close {
      order: 0;
    }
    .buttons {
      width: 100%;
      margin-left: 0;
    }
    .buttons .btn {
      flex: 1;
    }
  }
</style>
