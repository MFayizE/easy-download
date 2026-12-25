<script lang="ts">
  import { untrack } from "svelte";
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
    FilePresence,
    InspectedSegmentsPayload,
    SlowAction,
    VerifyView,
  } from "../types";
  import { isTorrent } from "../fileKind";
  import { describeRecovery } from "../errorRecovery";
  import {
    canCancel,
    canHandOff,
    canOpen,
    canPause,
    canRefresh,
    canRelink,
    canResume,
  } from "../rowState";
  import type { SettingsTarget } from "../settingsIndex";
  import Icon from "../brand/Icon.svelte";
  import Menu, { type MenuItem } from "./Menu.svelte";
  import ReceiptCheck from "./settings/ReceiptCheck.svelte";
  import SegmentMap from "./SegmentMap.svelte";
  import SpeedSparkline from "./SpeedSparkline.svelte";
  import WhySlow from "./WhySlow.svelte";

  type InspectorTab = "overview" | "segments" | "peers" | "log";
  interface Action extends MenuItem {
    primary?: boolean;
    expanded?: boolean;
  }

  const TABS: readonly { id: InspectorTab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "segments", label: "Segments" },
    { id: "peers", label: "Peers" },
    { id: "log", label: "Log" },
  ];
  const PRESENCE: Record<FilePresence, string> = {
    NotFinalized: "Not complete yet",
    Present: "In its folder",
    Relocated: "Moved, but found again",
    Missing: "Not found. It was moved or deleted.",
  };
  const MAX_IN_HEADER = 4;
  const ARCHIVE_FILE = /\.(zip|7z|tar|tgz|tbz2|tzst|txz|gz|bz2|zst|xz|rar)$/i;
  const MEDIA_FILE = /\.(mp4|mkv|webm|mov|avi|mp3|flac|ogg|wav|m4a|aac|opus)$/i;
  const uid = $props.id();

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
    onOpenSettings?: (at: SettingsTarget) => void;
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
  let speedHistory = $state<number[]>([]);
  let speedRowId = $state<string | null>(null);

  $effect(() => {
    const id = effectiveRow?.id ?? null;
    const bps = activeSpeed;
    untrack(() => {
      if (id !== speedRowId) {
        speedRowId = id;
        speedHistory = bps > 0 ? [bps] : [];
      } else if (id) {
        speedHistory = [...speedHistory.slice(-39), bps];
      }
    });
  });

  // Poll the swarm view only while the Peers tab is the visible one.
  $effect(() => {
    const id = open && shownTab === "peers" ? (detail?.summary ?? row)?.id : undefined;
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
    else if (action === "change_speed_limit") onOpenSettings?.("limit");
  }

  const torrent = $derived(!!effectiveRow && isTorrent(effectiveRow));
  const tabs = $derived(TABS.filter((t) => t.id !== "peers" || torrent));
  const shownTab = $derived(activeTab === "peers" && !torrent ? "overview" : activeTab);

  const signatureFailed = $derived(detail?.signature?.status === "failed");
  /** A file whose signature failed after the download can be checked again. */
  const verifiable = $derived(
    !!effectiveRow &&
      (canOpen(effectiveRow) || (signatureFailed && effectiveRow.filePresence === "Present")),
  );

  /** What can be done now, the most useful first. */
  const actions = $derived.by((): Action[] => {
    const r = effectiveRow;
    if (!r) return [];
    const usable = canOpen(r);
    const playable =
      ["Completed", "Running", "Paused"].includes(r.state) && MEDIA_FILE.test(r.filename);
    const list: (Action | false | undefined)[] = [
      canRefresh(r) && {
        label: "New link",
        icon: "refresh",
        primary: true,
        run: () => onOpenRefresh(r),
      },
      canResume(r) && {
        label: pausedByMetered ? "Resume anyway" : "Resume",
        icon: "play",
        primary: true,
        run: () => onResume(r),
      },
      canPause(r) && { label: "Pause", icon: "pause", run: () => onPause(r) },
      usable && { label: "Open", icon: "external", primary: true, run: () => onOpenFile(r.id) },
      canRelink(r) && {
        label: "Locate file",
        icon: "link",
        primary: !usable,
        run: () => onOpenRelink(r),
      },
      usable && { label: "Show in folder", icon: "folder", run: () => onRevealInFolder(r.id) },
      verifiable && {
        label: "Verify",
        icon: "shield-check",
        expanded: verifyOpen,
        run: () => {
          verifyOpen = !verifyOpen;
          activeTab = "overview";
        },
      },
      r.state === "Failed" && {
        label: "Restart from 0",
        icon: "history",
        run: () => onRestartFromZero(r),
      },
      canHandOff(r) &&
        !!onOpenHandoff && { label: "Send to another computer…", icon: "server", run: () => onOpenHandoff(r) },
      playable &&
        !!onPreviewMedia && {
          label: "Preview in player",
          icon: "video",
          run: () => onPreviewMedia(r.id),
        },
      usable &&
        ARCHIVE_FILE.test(r.filename) &&
        !!onExtract && { label: "Extract", icon: "extract", run: () => onExtract(r.id) },
      canCancel(r) && {
        label: "Cancel",
        icon: "ban",
        danger: true,
        first: true,
        run: () => onCancel(r),
      },
      usable && {
        label: "Delete file…",
        icon: "trash",
        danger: true,
        first: true,
        run: () => onDelete([r.id], true),
      },
      canRelink(r) &&
        !usable && {
          label: "Remove from list",
          icon: "trash",
          danger: true,
          first: true,
          run: () => onDelete([r.id], false),
        },
    ];
    return list.filter((item): item is Action => !!item);
  });
  const inHeader = $derived(actions.slice(0, MAX_IN_HEADER));
  const inMenu = $derived(actions.slice(MAX_IN_HEADER));

  let menuAt = $state<{ x: number; y: number } | null>(null);
  let menuWasOpen = false;

  function openMenu(e: MouseEvent & { currentTarget: HTMLElement }) {
    const box = e.currentTarget.getBoundingClientRect();
    menuAt = menuWasOpen ? null : { x: box.left, y: box.bottom + 4 };
    menuWasOpen = false;
    // The click is not one outside of the menu.
    e.stopPropagation();
  }

  function onTabKey(e: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const at = tabs.findIndex((t) => t.id === shownTab);
    const next = tabs.at((at + step) % tabs.length);
    if (!next) return;
    activeTab = next.id;
    document.getElementById(`${uid}-${next.id}`)?.focus();
  }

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
          {formatStateLabel(effectiveRow.state, effectiveRow.pauseReason, effectiveRow.errorCode)}
          {#if effectiveRow.state === "Finalizing" && progressPercent !== null}{progressPercent}%{/if}
        </span>
        {#if activeProtocol}
          <span class="badge mono">{formatProtocol(activeProtocol)}</span>
        {/if}
        {#if detail?.handoff}
          <span class="badge info">Handed off to {detail.handoff.remoteLabel}</span>
        {/if}
        {#if detail?.motwMechanism}
          <span
            class="badge info"
            title={`The system knows that this file comes from the internet (${detail.motwMechanism}).`}
          >
            <Icon name="shield" size={16} />
            <span>From the internet</span>
          </span>
        {/if}
      </div>

      <div class="header-actions">
        {#each inHeader as action (action.label)}
          <button
            type="button"
            class="btn small"
            class:primary={action.primary}
            class:ghost={action.danger}
            class:danger={action.danger}
            aria-expanded={action.expanded}
            onclick={action.run}
          >
            <Icon name={action.icon} size={16} />
            <span>{action.label}</span>
          </button>
        {/each}
        {#if inMenu.length > 0}
          <button
            type="button"
            class="btn small"
            aria-haspopup="menu"
            aria-expanded={menuAt !== null}
            onpointerdown={() => (menuWasOpen = menuAt !== null)}
            onclick={openMenu}
          >
            <Icon name="more" size={16} />
            <span>More</span>
          </button>
        {/if}
      </div>

      <div class="window-actions">
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label={dock === "bottom" ? "Dock inspector right" : "Dock inspector bottom"}
          title={dock === "bottom" ? "Dock right" : "Dock bottom"}
          onclick={onDockToggle}
        >
          <Icon name="sidebar" size={16} />
        </button>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Close inspector"
          title="Close (Ctrl+I)"
          onclick={onClose}
        >
          <Icon name="close" size={16} />
        </button>
      </div>
    </div>

    <div class="tabs" role="tablist" aria-label="Inspector sections">
      {#each tabs as tab (tab.id)}
        <button
          type="button"
          role="tab"
          id={`${uid}-${tab.id}`}
          class="tab"
          class:active={shownTab === tab.id}
          aria-selected={shownTab === tab.id}
          aria-controls={`${uid}-panel`}
          tabindex={shownTab === tab.id ? 0 : -1}
          onclick={() => (activeTab = tab.id)}
          onkeydown={onTabKey}
        >
          {tab.label}
        </button>
      {/each}
    </div>

    <div
      class="drawer-body"
      role="tabpanel"
      id={`${uid}-panel`}
      aria-labelledby={`${uid}-${shownTab}`}
    >
      {#if verifyOpen && verifiable}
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
            class="btn small"
            onclick={() => onCopy(verifyResult!.computedHex, "checksum")}
          >
            Copy
          </button>
        </div>
      {/if}

      {#if shownTab === "overview"}
        {@const recovery = describeRecovery(effectiveRow)}
        {#if recovery}
          <div class="recovery-card" role="status">
            <div class="recovery-copy">
              <strong>{recovery.title}</strong>
              <p class="hint">{recovery.explanation}</p>
            </div>
            {#if recovery.actionLabel && recovery.actionKind}
              <button
                type="button"
                class="btn small"
                onclick={() => {
                  if (recovery.actionKind === "refresh") onOpenRefresh(effectiveRow);
                  else if (recovery.actionKind === "relink") onOpenRelink(effectiveRow);
                  else if (recovery.actionKind === "resume") onResume(effectiveRow);
                  else if (recovery.actionKind === "settings") onOpenSettings?.("general");
                }}
              >
                {recovery.actionLabel}
              </button>
            {/if}
          </div>
        {/if}
        {#if explainsSpeed && loadDiagnostics}
          <WhySlow id={effectiveRow.id} load={loadDiagnostics} onAction={handleSlowAction} />
        {/if}
        <dl class="kv-grid">
          <dt>Address</dt>
          <dd class="copyable">
            <span class="mono ellipsis" title={effectiveRow.url}>{effectiveRow.url}</span>
            <button type="button" class="btn small" onclick={() => onCopy(effectiveRow.url, "URL")}>Copy</button>
          </dd>

          <dt>{detail?.finalPath ? "Saved as" : "Folder"}</dt>
          <dd class="mono ellipsis" title={detail?.finalPath ?? effectiveRow.destDir}>
            {detail?.finalPath ?? effectiveRow.destDir}
          </dd>

          <dt>Progress</dt>
          <dd class="num progress-row">
            <span>
              {formatBytes(progressRow?.downloadedBytes)} / {formatBytes(progressRow?.totalBytes)}
              {#if progressPercent !== null} · {progressPercent}%{/if}
              {#if activeSpeed > 0} · {formatSpeed(activeSpeed)}{/if}
            </span>
            {#if speedHistory.some((v) => v > 0)}
              <SpeedSparkline samples={speedHistory} width={110} height={18} />
            {/if}
          </dd>

          <dt>Category</dt>
          <dd>{effectiveRow.category}</dd>

          <dt>File</dt>
          <dd class:err-text={effectiveRow.filePresence === "Missing"}>
            {PRESENCE[effectiveRow.filePresence]}
          </dd>

          {#if detail && canCancel(effectiveRow) && !torrent}
            <dt>After a break</dt>
            <dd>
              {detail.acceptRanges
                ? "Continues where it stopped"
                : "The server cannot continue a download, so it starts again"}
            </dd>
          {/if}

          {#if detail?.computedBlake3}
            <dt>Checksum (BLAKE3)</dt>
            <dd class="copyable">
              <span class="mono ellipsis" title={detail.computedBlake3}>{detail.computedBlake3}</span>
              <button
                type="button"
                class="btn small"
                onclick={() => onCopy(detail.computedBlake3!, "BLAKE3")}
              >
                Copy
              </button>
            </dd>
          {/if}

          {#if detail?.computedSha256}
            <dt>Checksum (SHA-256)</dt>
            <dd class="copyable">
              <span class="mono ellipsis" title={detail.computedSha256}>{detail.computedSha256}</span>
              <button
                type="button"
                class="btn small"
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
            <dt class="top">Receipt</dt>
            <dd class="receipt">
              <button
                type="button"
                class="btn small"
                onclick={() => onExportReceipt(effectiveRow.id)}
              >
                Export receipt…
              </button>
              <span class="receipt-note">
                Signed by this installation — detects later changes; does not prove origin to third
                parties
              </span>
              <ReceiptCheck />
            </dd>
          {/if}

          {#if detail?.errorMessage}
            <dt>Error</dt>
            <dd class="err-text">{detail.errorMessage}</dd>
          {/if}
        </dl>
        {#if detail?.etag || detail?.lastModified}
          <details class="advanced">
            <summary>Technical details</summary>
            <dl class="kv-grid">
              {#if detail.etag}
                <dt>File version (ETag)</dt>
                <dd class="mono ellipsis" title={detail.etag}>{detail.etag}</dd>
              {/if}
              {#if detail.lastModified}
                <dt>Changed on server</dt>
                <dd class="mono ellipsis">{detail.lastModified}</dd>
              {/if}
            </dl>
          </details>
        {/if}
      {:else if shownTab === "segments"}
        <SegmentMap
          segments={segmentsToRender}
          totalBytes={effectiveRow.totalBytes}
          headTailPreview={effectiveRow.priorityMode === "HeadTailPreview"}
          selectedSegmentId={selectedSegId}
          onSelectSegment={(id) => (selectedSegId = id)}
          onCopyRange={(range) => onCopy(range, "segment range")}
        />
      {:else if shownTab === "peers"}
        {#if peersError}
          <div class="muted">{peersError}</div>
        {:else if !peersView || peersView.id !== effectiveRow.id}
          <div class="muted">Loading peers…</div>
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
      {:else if shownTab === "log"}
        {#if logs.length === 0}
          <div class="muted">No events recorded for this download in this session.</div>
        {:else}
          <ul class="log-list">
            {#each logs as entry, i (i)}
              <li class="mono">{entry}</li>
            {/each}
          </ul>
        {/if}
      {/if}
    </div>
  </aside>

  {#if menuAt}
    <Menu
      x={menuAt.x}
      y={menuAt.y}
      label="More actions"
      items={inMenu}
      onClose={() => (menuAt = null)}
    />
  {/if}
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
    flex: 1 1 240px;
  }
  .drawer-title {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .window-actions {
    display: flex;
  }
  /* In a narrow drawer the actions get a line of their own. */
  .dock-right .title-wrap {
    flex: 1 1 calc(100% - 64px);
    flex-wrap: wrap;
  }
  .dock-right .header-actions {
    order: 1;
    width: 100%;
  }
  .top {
    align-self: start;
    line-height: 24px;
  }
  details {
    margin-top: var(--sp-3);
  }
  .dock-right .kv-grid {
    grid-template-columns: 104px minmax(0, 1fr);
  }
  .receipt {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-1);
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
    grid-template-columns: 140px minmax(0, 1fr);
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
  .kv-grid dd.progress-row {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    flex-wrap: wrap;
    text-align: left;
  }
  .recovery-card {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: 10px 12px;
    margin-bottom: var(--sp-3);
    border-left: 3px solid var(--status-warning);
    border-radius: var(--radius-sm);
    background: var(--status-warning-bg);
  }
  .recovery-copy {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .recovery-copy strong {
    font-size: var(--fs-sm);
    color: var(--status-warning);
  }
  .copyable {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  dd.num {
    text-align: left;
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
</style>
