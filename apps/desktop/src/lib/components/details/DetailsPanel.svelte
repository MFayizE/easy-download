<script lang="ts">
  import { untrack } from "svelte";
  import Icon from "../../brand/Icon.svelte";
  import { isTorrent } from "../../fileKind";
  import { formatBytes, formatEta, formatSpeed } from "../../format";
  import { commandsFor, type CommandId, type RowActions, type Work } from "../../rowActions";
  import { canOpen } from "../../rowState";
  import type { SettingsTarget } from "../../settingsIndex";
  import type {
    ChecksumAlgo,
    DownloadDetailView,
    DownloadDiagnostics,
    DownloadPeersView,
    DownloadRow,
    InspectedSegmentsPayload,
    VerifyView,
  } from "../../types";
  import Menu, { type MenuItem } from "../Menu.svelte";
  import SpeedSparkline from "../shell/SpeedSparkline.svelte";
  import StatusCell from "../list/StatusCell.svelte";
  import DetailsOverview from "./DetailsOverview.svelte";
  import PeersPanel from "./PeersPanel.svelte";
  import SegmentMap from "./SegmentMap.svelte";
  import VerifyForm from "./VerifyForm.svelte";

  type Tab = "overview" | "segments" | "peers" | "log";
  type ActionId = CommandId | "verify" | "preview" | "restart";
  interface Action extends MenuItem {
    id: ActionId;
    expanded?: boolean;
  }

  const TABS: readonly { id: Tab; label: string }[] = [
    { id: "overview", label: "Overview" },
    { id: "segments", label: "Segments" },
    { id: "peers", label: "Peers" },
    { id: "log", label: "Log" },
  ];
  /** The first three of these that apply are buttons. The others are in the menu. */
  const BUTTONS: readonly ActionId[] = [
    "resume",
    "pause",
    "refresh",
    "stop",
    "skip",
    "open",
    "relink",
    "extract",
    "reveal",
    "verify",
    "preview",
    "cancel",
    "remove",
  ];
  const MAX_BUTTONS = 3;
  /** These stand out when they are the first button. */
  const MAIN: readonly ActionId[] = ["resume", "refresh", "open", "relink"];
  const MIN_HEIGHT = 200;
  const MEDIA_FILE = /\.(mp4|mkv|webm|mov|avi|mp3|flac|ogg|wav|m4a|aac|opus)$/i;
  /** Samples of the speed, about one each second. */
  const SAMPLES = 60;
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
    actions,
    work,
    onRestartFromZero,
    onVerify,
    onCopy,
    onPreviewMedia,
    loadPeers,
    loadDiagnostics,
    onOpenSettings,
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
    /** Missing when the window has room for one side only. */
    onDockToggle?: (() => void) | undefined;
    actions: RowActions;
    work: Work;
    onRestartFromZero: (row: DownloadRow) => void;
    onVerify: (
      id: string,
      algo?: ChecksumAlgo,
      expectedHex?: string,
      checkSignature?: boolean,
    ) => Promise<VerifyView | null>;
    onCopy: (text: string, label: string) => void;
    onPreviewMedia: (id: string) => void;
    loadPeers?: (id: string) => Promise<DownloadPeersView>;
    loadDiagnostics?: (id: string) => Promise<DownloadDiagnostics>;
    onOpenSettings?: (at: SettingsTarget) => void;
    onExportReceipt?: (id: string) => void;
  } = $props();

  let activeTab = $state<Tab>("overview");
  let segmentId = $state<number | null>(null);
  let verifyOpen = $state(false);

  // `row` follows the live progress; `detail` is a snapshot.
  const shown = $derived(row ?? detail?.summary ?? null);
  const live = $derived(liveSegments && liveSegments.id === shown?.id ? liveSegments : null);
  const own = $derived(detail && detail.summary.id === shown?.id ? detail : null);
  const speed = $derived(live?.speedBps ?? shown?.speedBps ?? 0);
  const running = $derived(shown?.state === "Running");
  const torrent = $derived(!!shown && isTorrent(shown));
  const tabs = $derived(TABS.filter((t) => t.id !== "peers" || torrent));
  const shownTab = $derived(activeTab === "peers" && !torrent ? "overview" : activeTab);

  const amount = $derived.by(() => {
    if (!shown) return "";
    const { downloadedBytes, totalBytes, state } = shown;
    if (state === "Completed") return formatBytes(totalBytes ?? downloadedBytes);
    if (totalBytes === null) return `${formatBytes(downloadedBytes)}, size not known`;
    return `${formatBytes(downloadedBytes)} of ${formatBytes(totalBytes)}`;
  });
  const pace = $derived(
    running && speed > 0
      ? [formatSpeed(speed), shown?.etaSecs != null && `${formatEta(shown.etaSecs)} left`]
          .filter(Boolean)
          .join(" · ")
      : "",
  );

  let samples = $state.raw<number[]>([]);
  $effect(() => {
    void shown?.id;
    return () => {
      samples = [];
      verifyOpen = false;
      segmentId = null;
    };
  });
  $effect(() => {
    const now = speed;
    if (running) untrack(() => (samples = [...samples.slice(1 - SAMPLES), now]));
  });

  /** A file whose signature failed after the download can be checked again. */
  const verifiable = $derived(
    !!shown &&
      (canOpen(shown) ||
        (own?.signature?.status === "failed" && shown.filePresence === "Present")),
  );

  /** What can be done now. */
  const commands = $derived.by((): Action[] => {
    const r = shown;
    if (!r) return [];
    const list: Action[] = commandsFor([r], [r.id], actions, work).filter((c) => c.id !== "inspect");
    if (verifiable) {
      list.push({
        id: "verify",
        label: "Verify",
        icon: "shield-check",
        first: true,
        expanded: verifyOpen,
        run: () => {
          verifyOpen = !verifyOpen;
          activeTab = "overview";
        },
      });
    }
    if (["Completed", "Running", "Paused"].includes(r.state) && MEDIA_FILE.test(r.filename)) {
      const run = () => onPreviewMedia(r.id);
      list.push({ id: "preview", label: "Preview in player", icon: "video", run });
    }
    if (r.state === "Failed") {
      const run = () => onRestartFromZero(r);
      list.push({ id: "restart", label: "Restart from 0", icon: "history", first: true, run });
    }
    return list;
  });
  const buttons = $derived(
    BUTTONS.flatMap((id) => commands.find((c) => c.id === id) ?? []).slice(0, MAX_BUTTONS),
  );
  const more = $derived(commands.filter((c) => !buttons.includes(c)));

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

  const maxHeight = () => Math.max(MIN_HEIGHT, Math.floor(window.innerHeight * 0.6));
  const resizeTo = (px: number) =>
    onHeightChange(Math.max(MIN_HEIGHT, Math.min(maxHeight(), Math.round(px))));

  let drag: { y: number; height: number } | null = null;

  function startDrag(e: PointerEvent & { currentTarget: HTMLElement }) {
    e.preventDefault();
    e.currentTarget.setPointerCapture(e.pointerId);
    drag = { y: e.clientY, height: heightPx };
  }

  function onResizeKey(e: KeyboardEvent) {
    const step = { ArrowUp: 24, ArrowDown: -24 }[e.key];
    if (!step) return;
    e.preventDefault();
    resizeTo(heightPx + step);
  }
</script>

{#if open && shown}
  <aside
    class:right={dock === "right"}
    style:height={dock === "bottom" ? `${heightPx}px` : undefined}
    aria-label="Download details"
  >
    {#if dock === "bottom"}
      <div
        class="grip"
        role="slider"
        aria-orientation="vertical"
        aria-label="Height of the details"
        aria-valuenow={heightPx}
        aria-valuemin={MIN_HEIGHT}
        aria-valuemax={maxHeight()}
        tabindex="0"
        onpointerdown={startDrag}
        onpointermove={(e) => drag && resizeTo(drag.height + drag.y - e.clientY)}
        onpointerup={() => (drag = null)}
        onpointercancel={() => (drag = null)}
        onkeydown={onResizeKey}
      ></div>
    {/if}

    <header>
      <div class="title">
        <h2 title={shown.filename}>{shown.filename}</h2>
        {#if onDockToggle}
          <button
            type="button"
            class="btn ghost icon-only small"
            aria-label={dock === "bottom" ? "Show details on the right" : "Show details below"}
            title={dock === "bottom" ? "Show on the right" : "Show below"}
            onclick={onDockToggle}
          >
            <span class="dock-icon" class:turned={dock === "right"}>
              <Icon name="sidebar" size={16} />
            </span>
          </button>
        {/if}
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Close details"
          title="Close (Ctrl+I)"
          onclick={onClose}
        >
          <Icon name="close" size={16} />
        </button>
      </div>

      <div class="progress">
        <div class="status"><StatusCell row={shown} doing={work.doing.get(shown.id)} /></div>
        <span class="num">{amount}</span>
        {#if pace}<span class="num">{pace}</span>{/if}
        {#if running && samples.length > 1}
          <span class="graph"><SpeedSparkline {samples} width={96} height={20} /></span>
        {/if}
      </div>

      <div class="buttons">
        {#each buttons as action, i (action.id)}
          <button
            type="button"
            class="btn small"
            class:primary={i === 0 && MAIN.includes(action.id)}
            class:ghost={action.danger}
            class:danger={action.danger}
            aria-expanded={action.expanded}
            onclick={action.run}
          >
            {#if action.icon}<Icon name={action.icon} size={16} />{/if}
            <span>{action.label}</span>
          </button>
        {/each}
        {#if more.length > 0}
          <button
            type="button"
            class="btn icon-only small"
            aria-label="More"
            title="More"
            aria-haspopup="menu"
            aria-expanded={menuAt !== null}
            onpointerdown={() => (menuWasOpen = menuAt !== null)}
            onclick={openMenu}
          >
            <Icon name="more" size={16} />
          </button>
        {/if}
      </div>
    </header>

    <div class="tabs" role="tablist" aria-label="Details">
      {#each tabs as tab (tab.id)}
        <button
          type="button"
          role="tab"
          id={`${uid}-${tab.id}`}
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

    <div class="body" role="tabpanel" id={`${uid}-panel`} aria-labelledby={`${uid}-${shownTab}`}>
      {#if shownTab === "overview"}
        {#if verifyOpen && verifiable}
          <VerifyForm
            onVerify={(algo, hex, signature) => onVerify(shown.id, algo, hex, signature)}
            {onCopy}
          />
        {/if}
        <DetailsOverview
          row={shown}
          detail={own}
          protocol={live?.protocol ?? own?.protocol ?? shown.protocol}
          onResume={(row) => actions.resume([row.id])}
          {onCopy}
          {onOpenSettings}
          {onExportReceipt}
          {loadDiagnostics}
        />
      {:else if shownTab === "segments"}
        <SegmentMap
          segments={live?.segments ?? own?.segments ?? []}
          totalBytes={shown.totalBytes}
          headTailPreview={shown.priorityMode === "HeadTailPreview"}
          selectedSegmentId={segmentId}
          onSelectSegment={(id) => (segmentId = id)}
          onCopyRange={(range) => onCopy(range, "segment range")}
        />
      {:else if shownTab === "peers"}
        {#if loadPeers}<PeersPanel id={shown.id} load={loadPeers} />{/if}
      {:else if logs.length === 0}
        <p class="hint">No events recorded for this download in this session.</p>
      {:else}
        <ul>
          {#each logs as entry, i (i)}<li>{entry}</li>{/each}
        </ul>
      {/if}
    </div>
  </aside>

  {#if menuAt}
    <Menu
      x={menuAt.x}
      y={menuAt.y}
      label="More actions"
      items={more}
      onClose={() => (menuAt = null)}
    />
  {/if}
{/if}

<style>
  aside {
    position: relative;
    display: flex;
    flex: none;
    flex-direction: column;
    max-height: 60vh;
    border-top: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    font-size: var(--fs-sm);
    container: details / inline-size;
  }
  aside.right {
    width: var(--panel-w);
    max-width: 45vw;
    height: 100%;
    max-height: none;
    border-top: 0;
    border-left: var(--hairline) solid var(--line-hairline);
  }
  .grip {
    position: absolute;
    z-index: 1;
    top: -4px;
    right: 0;
    left: 0;
    height: 8px;
    cursor: row-resize;
  }
  .grip:is(:hover, :focus-visible) {
    outline: none;
  }
  .grip:is(:hover, :focus-visible)::after {
    content: "";
    position: absolute;
    inset: 3px 0;
    background: var(--accent);
  }

  header {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    align-items: center;
    gap: var(--sp-1) var(--sp-4);
    padding: var(--sp-3) var(--sp-4);
  }
  .title {
    display: flex;
    grid-column: 1 / -1;
    align-items: flex-start;
    gap: var(--sp-1);
  }
  h2 {
    flex: 1;
    margin: 0;
    padding: 3px 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-bold);
    line-height: 20px;
    overflow: hidden;
    overflow-wrap: anywhere;
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  .dock-icon {
    display: flex;
    transform: rotate(180deg);
  }
  .dock-icon.turned {
    transform: rotate(-90deg);
  }
  .progress {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px var(--sp-4);
    min-height: 26px;
    color: var(--text-secondary);
  }
  .status {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    max-width: 260px;
  }
  .status :global(.track) {
    min-width: 120px;
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  @container details (max-width: 620px) {
    header {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--sp-2);
    }
    .status {
      flex: 1 0 100%;
      max-width: none;
    }
    .graph {
      margin-left: auto;
    }
  }

  .tabs {
    display: flex;
    flex: none;
    gap: var(--sp-4);
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .tabs button {
    height: 30px;
    padding: 0;
    border: 0;
    border-bottom: 2px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  .tabs button:hover {
    color: var(--text-primary);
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
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: 5px 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-xs);
    overflow-wrap: anywhere;
  }
</style>
