<script lang="ts">
  import {
    formatBytes,
    formatPercent,
    formatPostproc,
    formatProtocol,
    formatSignature,
    formatSpeed,
    formatStateLabel,
  } from "../format";
  import type {
    ChecksumAlgo,
    DownloadDetailView,
    DownloadDiagnostics,
    DownloadPeersView,
    DownloadRow,
    InspectedSegmentsPayload,
    SlowAction,
    VerifyView,
  } from "../types";
  import Icon from "../brand/Icon.svelte";
  import SegmentMap from "./SegmentMap.svelte";
  import WhySlow from "./WhySlow.svelte";

  export type InspectorTab = "overview" | "segments" | "peers" | "log" | "rules";

  let {
    open,
    dock,
    heightPx,
    row,
    detail,
    liveSegments,
    logs,
    onClose,
    onHeightChange,
    onDockToggle,
    onPause,
    onResume,
    onRestartFromZero,
    onCancel,
    onOpenFile,
    onRevealInFolder,
    onVerify,
    onOpenRefresh,
    onOpenRelink,
    onDelete,
    onCopy,
    onExtract,
    onPreviewMedia,
    loadPeers,
    loadDiagnostics,
    onOpenSettings,
    onOpenHandoff,
    onExportReceipt,
  }: {
    open: boolean;
    dock: "bottom" | "right";
    heightPx: number;
    row: DownloadRow | null;
    detail: DownloadDetailView | null;
    liveSegments: InspectedSegmentsPayload | null;
    logs: readonly string[];
    onClose: () => void;
    onHeightChange: (px: number) => void;
    onDockToggle: () => void;
    onPause: (row: DownloadRow) => void;
    onResume: (row: DownloadRow) => void;
    onRestartFromZero: (row: DownloadRow) => void;
    onCancel: (row: DownloadRow) => void;
    onOpenFile: (id: string) => void;
    onRevealInFolder: (id: string) => void;
    onVerify: (
      id: string,
      algo?: ChecksumAlgo,
      expectedHex?: string,
      checkSignature?: boolean,
    ) => Promise<VerifyView | null>;
    onOpenRefresh: (row: DownloadRow) => void;
    onOpenRelink: (row: DownloadRow) => void;
    onDelete: (ids: string[], deleteFile: boolean) => void;
    onCopy: (text: string, label: string) => void;
    onExtract?: (id: string) => void;
    onPreviewMedia?: (id: string) => void;
    /** Fetches the swarm view; the Peers tab polls it while it is open. */
    loadPeers?: (id: string) => Promise<DownloadPeersView>;
    /** Explains the speed; polled while the Overview tab of a transfer is open. */
    loadDiagnostics?: (id: string) => Promise<DownloadDiagnostics>;
    onOpenSettings?: (tab: "general" | "schedule") => void;
    onOpenHandoff?: (row: DownloadRow) => void;
    onExportReceipt?: (id: string) => void;
  } = $props();

  let activeTab = $state<InspectorTab>("overview");
  let selectedSegId = $state<number | null>(null);
  let verifyAlgo = $state<ChecksumAlgo>("blake3");
  let verifyExpectedHex = $state("");
  let verifySignature = $state(false);
  let verifyResult = $state<VerifyView | null>(null);
  let verifyOpen = $state(false);
  let verifying = $state(false);
  let dragging = $state<{ startY: number; startH: number } | null>(null);

  let peersView = $state<DownloadPeersView | null>(null);
  let peersError = $state<string | null>(null);

  // Poll the swarm view only while the Peers tab is the visible one.
  $effect(() => {
    const id = open && activeTab === "peers" ? (detail?.summary ?? row)?.id : undefined;
    const load = loadPeers;
    if (!id || !load) {
      return;
    }
    let cancelled = false;
    const tick = async () => {
      try {
        const next = await load(id);
        if (!cancelled) {
          peersView = next;
          peersError = null;
        }
      } catch {
        if (!cancelled) peersError = "Peers are unavailable right now.";
      }
    };
    void tick();
    const timer = setInterval(() => void tick(), 2000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  });

  let effectiveRow = $derived(detail?.summary ?? row);
  let segmentsToRender = $derived(
    liveSegments && effectiveRow && liveSegments.id === effectiveRow.id
      ? liveSegments.segments
      : (detail?.segments ?? []),
  );
  let activeProtocol = $derived(
    (liveSegments && effectiveRow && liveSegments.id === effectiveRow.id
      ? liveSegments.protocol
      : detail?.protocol) ?? effectiveRow?.protocol,
  );
  let activeSpeed = $derived(
    liveSegments && effectiveRow && liveSegments.id === effectiveRow.id
      ? liveSegments.speedBps
      : (effectiveRow?.speedBps ?? 0),
  );

  // `row` follows the live progress; `detail` is a snapshot.
  let progressRow = $derived(row && row.id === effectiveRow?.id ? row : effectiveRow);
  let progressPercent = $derived(
    progressRow?.totalBytes
      ? Math.round(formatPercent(progressRow.downloadedBytes, progressRow.totalBytes))
      : null,
  );
  let pausedByMetered = $derived(
    effectiveRow?.state === "Paused" && effectiveRow.pauseReason === "metered",
  );
  let explainsSpeed = $derived(effectiveRow?.state === "Running" || pausedByMetered);

  function handleSlowAction(action: SlowAction) {
    if (action === "resume_anyway" && effectiveRow) onResume(effectiveRow);
    else if (action === "change_schedule") onOpenSettings?.("schedule");
    else if (action === "change_speed_limit") onOpenSettings?.("general");
  }

  // Conditional action-visibility matrix based on state + filePresence.
  let canOpen = $derived(
    effectiveRow?.state === "Completed" &&
      (effectiveRow.filePresence === "Present" || effectiveRow.filePresence === "Relocated"),
  );
  let canReveal = $derived(canOpen);
  let signatureFailed = $derived(detail?.signature?.status === "failed");
  // A file whose signature failed after the download can be checked again.
  let canVerify = $derived(
    canOpen || (signatureFailed && effectiveRow?.filePresence === "Present"),
  );
  let canExtract = $derived(
    canOpen &&
      effectiveRow !== null &&
      /\.(zip|7z|tar|tgz|tbz2|tzst|txz|gz|bz2|zst|xz|rar)$/i.test(effectiveRow.filename),
  );
  let canPreviewMedia = $derived(
    effectiveRow !== null &&
      (effectiveRow.state === "Completed" || effectiveRow.state === "Running" || effectiveRow.state === "Paused") &&
      /\.(mp4|mkv|webm|mov|avi|mp3|flac|ogg|wav|m4a|aac|opus)$/i.test(effectiveRow.filename),
  );
  let canRelink = $derived(
    effectiveRow?.state === "Completed" &&
      (effectiveRow.filePresence === "Missing" || effectiveRow.filePresence === "Relocated"),
  );
  let canRefresh = $derived(effectiveRow?.state === "AwaitingRefresh");
  let canPause = $derived(
    effectiveRow !== null &&
      (effectiveRow.state === "Running" ||
        effectiveRow.state === "Probing" ||
        effectiveRow.state === "Verifying" ||
        effectiveRow.state === "Finalizing" ||
        effectiveRow.state === "Queued"),
  );
  let canResume = $derived(
    effectiveRow !== null && (effectiveRow.state === "Paused" || effectiveRow.state === "Failed"),
  );
  let canRestartFromZero = $derived(effectiveRow?.state === "Failed");
  let canCancel = $derived(
    effectiveRow !== null &&
      effectiveRow.state !== "Completed" &&
      effectiveRow.state !== "Cancelled",
  );

  /** The daemon decides; this only hides the button where a hand-off makes no sense. */
  let canHandOff = $derived(canCancel && /^https?:/i.test(effectiveRow?.url ?? ""));

  $effect(() => {
    // Clear stale verify banner when switching selected download.
    void effectiveRow?.id;
    verifyResult = null;
  });

  function startDrag(e: PointerEvent) {
    if (dock !== "bottom") return;
    e.preventDefault();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dragging = { startY: e.clientY, startH: heightPx };
  }

  function onDragMove(e: PointerEvent) {
    if (!dragging) return;
    const maxH = Math.max(240, Math.floor(window.innerHeight * 0.6));
    const next = Math.max(160, Math.min(maxH, Math.round(dragging.startH + (dragging.startY - e.clientY))));
    onHeightChange(next);
  }

  function stopDrag() {
    dragging = null;
  }

  function handleResizeKey(e: KeyboardEvent) {
    if (dock !== "bottom") return;
    const maxH = Math.max(240, Math.floor(window.innerHeight * 0.6));
    if (e.key === "ArrowUp") {
      e.preventDefault();
      onHeightChange(Math.min(maxH, heightPx + 24));
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      onHeightChange(Math.max(160, heightPx - 24));
    }
  }

  async function runVerify() {
    if (!effectiveRow) return;
    verifying = true;
    try {
      const hex = verifyExpectedHex.trim() || undefined;
      verifyResult = await onVerify(effectiveRow.id, verifyAlgo, hex, verifySignature);
    } finally {
      verifying = false;
    }
  }
</script>

{#if open && effectiveRow}
  <aside
    class="drawer"
    class:dock-right={dock === "right"}
    style={dock === "bottom" ? `height:${heightPx}px;` : undefined}
    aria-label="Download inspector"
    onpointermove={onDragMove}
    onpointerup={stopDrag}
  >
    {#if dock === "bottom"}
      <div
        class="resize-bar"
        role="slider"
        aria-orientation="horizontal"
        aria-label="Resize inspector drawer"
        aria-valuenow={heightPx}
        aria-valuemin={160}
        aria-valuemax={600}
        tabindex="0"
        onpointerdown={startDrag}
        onkeydown={handleResizeKey}
      ></div>
    {/if}

    <div class="drawer-header">
      <div class="title-wrap">
        <span class="drawer-title" title={effectiveRow.filename}>{effectiveRow.filename}</span>
        <span class="badge">
          {formatStateLabel(effectiveRow.state, effectiveRow.pauseReason)}
          {#if effectiveRow.state === "Finalizing" && progressPercent !== null}{progressPercent}%{/if}
        </span>
        {#if activeProtocol}
          <span class="badge mono">{formatProtocol(activeProtocol)}</span>
        {/if}
        {#if detail?.handoff}
          <span class="badge info">Handed off to {detail.handoff.remoteLabel}</span>
        {/if}
        {#if detail?.motwMechanism}
          <span class="badge info" title="Mark-of-the-Web applied">
            <Icon name="shield" size={16} />
            <span>{detail.motwMechanism}</span>
          </span>
        {/if}
      </div>

      <div class="header-actions">
        {#if canOpen}
          <button type="button" class="btn secondary small" onclick={() => onOpenFile(effectiveRow.id)}>
            <Icon name="external" size={16} />
            <span>Open</span>
          </button>
        {/if}
        {#if canPreviewMedia && onPreviewMedia}
          <button type="button" class="btn secondary small" onclick={() => onPreviewMedia(effectiveRow.id)}>
            <Icon name="play" size={16} />
            <span>Preview in player</span>
          </button>
        {/if}
        {#if canExtract && onExtract}
          <button type="button" class="btn secondary small" onclick={() => onExtract(effectiveRow.id)}>
            <Icon name="folder" size={16} />
            <span>Extract</span>
          </button>
        {/if}
        {#if canReveal}
          <button type="button" class="btn secondary small" onclick={() => onRevealInFolder(effectiveRow.id)}>
            <Icon name="folder" size={16} />
            <span>Reveal</span>
          </button>
        {/if}
        {#if canVerify}
          <button
            type="button"
            class="btn secondary small"
            aria-expanded={verifyOpen}
            onclick={() => (verifyOpen = !verifyOpen)}
          >
            <Icon name="check" size={16} />
            <span>{verifying ? "Verifying…" : "Verify"}</span>
          </button>
        {/if}
        {#if canRefresh}
          <button type="button" class="btn primary small" onclick={() => onOpenRefresh(effectiveRow)}>
            <Icon name="refresh" size={16} />
            <span>Smart Refresh</span>
          </button>
        {/if}
        {#if canRelink}
          <button type="button" class="btn primary small" onclick={() => onOpenRelink(effectiveRow)}>
            <Icon name="folder" size={16} />
            <span>Relink</span>
          </button>
        {/if}
        {#if canPause}
          <button type="button" class="btn secondary small" onclick={() => onPause(effectiveRow)}>
            <Icon name="pause" size={16} />
            <span>Pause</span>
          </button>
        {/if}
        {#if canResume}
          <button type="button" class="btn primary small" onclick={() => onResume(effectiveRow)}>
            <Icon name="play" size={16} />
            <span>{pausedByMetered ? "Resume anyway" : "Resume"}</span>
          </button>
        {/if}
        {#if canRestartFromZero}
          <button type="button" class="btn danger small" onclick={() => onRestartFromZero(effectiveRow)}>
            Restart from 0
          </button>
        {/if}
        {#if canHandOff && onOpenHandoff}
          <button
            type="button"
            class="btn secondary small"
            onclick={() => onOpenHandoff(effectiveRow)}
          >
            <Icon name="external" size={16} />
            <span>Hand off…</span>
          </button>
        {/if}
        {#if canCancel}
          <button type="button" class="btn secondary small" onclick={() => onCancel(effectiveRow)}>
            <Icon name="ban" size={16} />
            <span>Cancel</span>
          </button>
        {/if}
        {#if canOpen}
          <button
            type="button"
            class="btn danger small"
            onclick={() => onDelete([effectiveRow.id], true)}
          >
            Delete…
          </button>
        {:else if canRelink}
          <button
            type="button"
            class="btn secondary small"
            onclick={() => onDelete([effectiveRow.id], false)}
          >
            Delete record
          </button>
        {/if}

        <button
          type="button"
          class="icon-btn"
          aria-label={dock === "bottom" ? "Dock inspector right" : "Dock inspector bottom"}
          title={dock === "bottom" ? "Dock right" : "Dock bottom"}
          onclick={onDockToggle}
        >
          <Icon name="sidebar" size={16} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label="Close inspector"
          title="Close (Ctrl+I)"
          onclick={onClose}
        >
          <Icon name="close" size={16} />
        </button>
      </div>
    </div>

    <div class="tabs" role="tablist" aria-label="Inspector sections">
      {#each [
        { id: "overview", label: "Overview" },
        { id: "segments", label: "Segments" },
        { id: "peers", label: "Peers" },
        { id: "log", label: "Log" },
        { id: "rules", label: "Rules" },
      ] as tab (tab.id)}
        <button
          type="button"
          role="tab"
          class="tab"
          class:active={activeTab === tab.id}
          aria-selected={activeTab === tab.id}
          onclick={() => (activeTab = tab.id as InspectorTab)}
        >
          {tab.label}
        </button>
      {/each}
    </div>

    <div class="drawer-body" role="tabpanel">
      {#if verifyOpen && canVerify}
        <form
          class="verify-form"
          onsubmit={(e) => {
            e.preventDefault();
            void runVerify();
          }}
        >
          <select aria-label="Checksum algorithm" bind:value={verifyAlgo}>
            <option value="blake3">BLAKE3</option>
            <option value="sha256">SHA-256</option>
            <option value="sha512">SHA-512</option>
            <option value="md5">MD5</option>
          </select>
          <input
            type="text"
            aria-label="Expected checksum hex (optional)"
            bind:value={verifyExpectedHex}
            placeholder="Expected hex (optional)"
            class="mono"
          />
          <label class="verify-signature">
            <input type="checkbox" bind:checked={verifySignature} />
            <span>Check the signature</span>
          </label>
          <button type="submit" class="btn primary small" disabled={verifying}>
            {verifying ? "Checking…" : "Run check"}
          </button>
        </form>
      {/if}

      {#if verifyResult}
        <div class="verify-banner" class:ok={verifyResult.matched} class:bad={!verifyResult.matched} role="status">
          <span>
            {verifyResult.matched ? "Checksum verified" : "Checksum mismatch"}
            ({verifyResult.algo.toUpperCase()}):
            <code>{verifyResult.computedHex.slice(0, 24)}…</code>
          </span>
          {#if verifyResult.signature}
            <span>Signature: {formatSignature(verifyResult.signature)}</span>
          {/if}
          <button
            type="button"
            class="mini-btn"
            onclick={() => onCopy(verifyResult!.computedHex, "checksum")}
          >
            Copy
          </button>
        </div>
      {/if}

      {#if activeTab === "overview"}
        {#if explainsSpeed && loadDiagnostics}
          <WhySlow id={effectiveRow.id} load={loadDiagnostics} onAction={handleSlowAction} />
        {/if}
        <dl class="kv-grid">
          <dt>URL</dt>
          <dd class="copyable">
            <span class="mono ellipsis" title={effectiveRow.url}>{effectiveRow.url}</span>
            <button type="button" class="mini-btn" onclick={() => onCopy(effectiveRow.url, "URL")}>Copy</button>
          </dd>

          <dt>Destination</dt>
          <dd class="mono ellipsis" title={detail?.finalPath ?? effectiveRow.destDir}>
            {detail?.finalPath ?? effectiveRow.destDir}
          </dd>

          <dt>Progress</dt>
          <dd class="num">
            {formatBytes(progressRow?.downloadedBytes)} / {formatBytes(progressRow?.totalBytes)}
            {#if progressPercent !== null} · {progressPercent}%{/if}
            {#if activeSpeed > 0} · {formatSpeed(activeSpeed)}{/if}
          </dd>

          <dt>Category</dt>
          <dd>{effectiveRow.category}</dd>

          <dt>File Presence</dt>
          <dd>{effectiveRow.filePresence}</dd>

          {#if detail?.etag}
            <dt>ETag</dt>
            <dd class="mono ellipsis">{detail.etag}</dd>
          {/if}

          {#if detail?.computedBlake3}
            <dt>BLAKE3</dt>
            <dd class="copyable">
              <span class="mono ellipsis" title={detail.computedBlake3}>{detail.computedBlake3}</span>
              <button
                type="button"
                class="mini-btn"
                onclick={() => onCopy(detail.computedBlake3!, "BLAKE3")}
              >
                Copy
              </button>
            </dd>
          {/if}

          {#if detail?.computedSha256}
            <dt>SHA-256</dt>
            <dd class="copyable">
              <span class="mono ellipsis" title={detail.computedSha256}>{detail.computedSha256}</span>
              <button
                type="button"
                class="mini-btn"
                onclick={() => onCopy(detail.computedSha256!, "SHA-256")}
              >
                Copy
              </button>
            </dd>
          {/if}

          {#if detail?.signature}
            <dt>Signature</dt>
            <dd class:err-text={signatureFailed}>{formatSignature(detail.signature)}</dd>
          {/if}

          {#if detail?.postprocStatus}
            <dt>After download</dt>
            <dd class:err-text={detail.postprocStatus === "blocked"}>
              {formatPostproc(detail.postprocStatus, detail.postprocMessage)}
            </dd>
          {/if}

          {#if effectiveRow.state === "Completed" && onExportReceipt}
            <dt>Receipt</dt>
            <dd>
              <button
                type="button"
                class="mini-btn"
                onclick={() => onExportReceipt(effectiveRow.id)}
              >
                Export receipt…
              </button>
              <span class="receipt-note">
                Signed by this installation — detects later changes; does not prove origin to third
                parties
              </span>
            </dd>
          {/if}

          {#if detail?.errorMessage}
            <dt>Error</dt>
            <dd class="err-text">{detail.errorMessage}</dd>
          {/if}
        </dl>
      {:else if activeTab === "segments"}
        <SegmentMap
          segments={segmentsToRender}
          totalBytes={effectiveRow.totalBytes}
          headTailPreview={effectiveRow.priorityMode === "HeadTailPreview"}
          selectedSegmentId={selectedSegId}
          onSelectSegment={(id) => (selectedSegId = id)}
          onCopyRange={(range) => onCopy(range, "segment range")}
        />
      {:else if activeTab === "peers"}
        {#if peersError}
          <div class="muted">{peersError}</div>
        {:else if !peersView || peersView.id !== effectiveRow.id}
          <div class="muted">Loading peers…</div>
        {:else if !peersView.isTorrent}
          <div class="muted">Peers are only shown for BitTorrent downloads.</div>
        {:else}
          <p class="hint">
            {peersView.peerCount} peers · {formatBytes(peersView.bytesFromPeers)} from peers ·
            {formatBytes(peersView.bytesFromWebseeds)} from web seeds
          </p>
          {#if peersView.webseeds.length > 0}
            <ul class="log-list">
              {#each peersView.webseeds as w (w.host)}
                <li class="mono">
                  web seed {w.host} · {formatBytes(w.bytesDownloaded)}{w.evicted ? " · evicted" : ""}
                </li>
              {/each}
            </ul>
          {/if}
          {#if peersView.peers.length > 0}
            <ul class="log-list" aria-label="Peers">
              {#each peersView.peers as p (p.addr)}
                <li class="mono">
                  {p.addr} · {formatBytes(p.bytesDownloaded)}{p.evicted ? " · evicted" : ""}
                </li>
              {/each}
            </ul>
          {/if}
        {/if}
      {:else if activeTab === "log"}
        {#if logs.length === 0}
          <div class="muted">No events recorded for this download in this session.</div>
        {:else}
          <ul class="log-list">
            {#each logs as entry, i (i)}
              <li class="mono">{entry}</li>
            {/each}
          </ul>
        {/if}
      {:else}
        <div class="muted">
          Category: <strong>{effectiveRow.category}</strong> · Destination:
          <code class="mono">{effectiveRow.destDir}</code>
          <p class="hint">Smart routing rule editor opens in Milestone 2.5 Settings &amp; Rules.</p>
        </div>
      {/if}
    </div>
  </aside>
{/if}

<style>
  .receipt-note {
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .verify-signature {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    white-space: nowrap;
  }
  .drawer {
    flex-shrink: 0;
    background: var(--bg-surface);
    border-top: var(--hairline) solid var(--line-strong);
    display: flex;
    flex-direction: column;
    min-height: 160px;
    max-height: 60vh;
    position: relative;
  }
  .drawer.dock-right {
    width: 380px;
    max-width: 45vw;
    height: 100%;
    max-height: none;
    border-top: 0;
    border-left: var(--hairline) solid var(--line-strong);
  }
  .resize-bar {
    height: 5px;
    cursor: row-resize;
    background: transparent;
    flex-shrink: 0;
  }
  .resize-bar:hover,
  .resize-bar:focus-visible {
    background: var(--accent);
    outline: none;
  }
  .drawer-header {
    padding: var(--sp-1) var(--sp-3);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
    flex-wrap: wrap;
  }
  .title-wrap {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    flex: 1;
  }
  .drawer-title {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .badge {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1px 6px;
    font-size: var(--fs-xs);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-hairline);
    color: var(--text-secondary);
    white-space: nowrap;
  }
  .badge.info {
    color: var(--status-info);
    border-color: var(--status-info);
  }
  .header-actions {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-wrap: wrap;
  }
  .tabs {
    display: flex;
    gap: 2px;
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
  }
  .tab {
    padding: 5px var(--sp-2);
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .tab.active {
    color: var(--text-primary);
    border-bottom-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .drawer-body {
    flex: 1;
    min-height: 0;
    overflow: auto;
    padding: var(--sp-2) var(--sp-3);
    font-size: var(--fs-xs);
  }
  .verify-form {
    display: flex;
    align-items: center;
    gap: 6px;
    margin-bottom: var(--sp-2);
    flex-wrap: wrap;
  }
  .verify-form select,
  .verify-form input {
    height: 24px;
    padding: 0 6px;
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: var(--fs-xs);
  }
  .verify-form input {
    flex: 1;
    min-width: 160px;
  }
  .verify-banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: var(--sp-1) var(--sp-2);
    margin-bottom: var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-hairline);
    background: var(--bg-subtle);
  }
  .verify-banner.ok {
    color: var(--status-success);
  }
  .verify-banner.bad {
    color: var(--status-danger);
  }
  .kv-grid {
    margin: 0;
    display: grid;
    grid-template-columns: 110px minmax(0, 1fr);
    gap: 4px var(--sp-2);
    align-items: center;
  }
  .kv-grid dt {
    color: var(--text-secondary);
    font-weight: var(--fw-medium);
  }
  .kv-grid dd {
    margin: 0;
    min-width: 0;
  }
  .copyable {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono {
    font-family: var(--font-mono);
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
  .err-text {
    color: var(--status-danger);
  }
  .log-list {
    margin: 0;
    padding-left: var(--sp-4);
    display: flex;
    flex-direction: column;
    gap: 3px;
  }
  .muted {
    color: var(--text-muted);
  }
  .hint {
    margin: var(--sp-2) 0 0;
    color: var(--text-secondary);
  }
  .btn {
    height: 24px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    display: inline-flex;
    align-items: center;
    gap: 4px;
    cursor: pointer;
    white-space: nowrap;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.secondary {
    background: var(--bg-subtle);
    border-color: var(--line-strong);
    color: var(--text-primary);
  }
  .btn.danger {
    background: var(--status-danger);
    color: var(--on-danger);
  }
  .mini-btn {
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-subtle);
    color: var(--text-primary);
    font-size: var(--fs-xs);
    cursor: pointer;
  }
  .icon-btn {
    width: 24px;
    height: 24px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-secondary);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .icon-btn:hover {
    background: var(--bg-hover);
    color: var(--text-primary);
  }
</style>
