<script lang="ts">
  import { onDestroy, onMount, tick } from "svelte";
  import { SvelteMap } from "svelte/reactivity";
  import Icon from "./lib/brand/Icon.svelte";
  import ProgressCard, { type CardAction } from "./lib/components/progress/ProgressCard.svelte";
  import SpeedMeter from "./lib/components/shell/SpeedMeter.svelte";
  import { needsAttention } from "./lib/checkLabels";
  import { messageOf } from "./lib/errors";
  import { formatPercent } from "./lib/format";
  import { api } from "./lib/ipc";
  import { canPause } from "./lib/rowState";
  import { applyTheme } from "./lib/theme";
  import type {
    ArrangeProgressArgs,
    DownloadRow,
    InspectedSegmentsPayload,
    ProgressEntry,
    StatsView,
  } from "./lib/types";

  const DETAILS_KEY = "downdeck-progress-details";
  /** `--deck-h` */
  const DECK_HEIGHT = 52;

  let items = $state<ProgressEntry[]>([]);
  let stats = $state<StatsView>({
    countsByState: {},
    countsByCategory: {},
    globalBps: 0,
    active: 0,
    queued: 0,
  });
  let closeWhenDone = $state(false);
  /** The window opens by itself for the next download. */
  let shows = $state(true);
  let loaded = $state(false);
  let error = $state<string | null>(null);
  /** The download that the user wants to see. */
  let chosen = $state<string | null>(null);
  let details = $state(readDetails());
  let segments = $state.raw<InspectedSegmentsPayload | null>(null);
  /** By download: its connections, and what is done with its complete file. */
  const workers = new SvelteMap<string, number>();
  const doing = new SvelteMap<string, string>();
  const busy = new SvelteMap<string, true>();

  let content = $state<HTMLElement | null>(null);
  let options = $state<HTMLElement | null>(null);
  let height = $state(0);
  let unlisteners: (() => void)[] = [];
  let closed = false;

  /** What is done with a complete file now. The daemon tells only later what it is. */
  const workOn = ({ row, postprocStatus, postprocMessage }: ProgressEntry) =>
    doing.get(row.id) ??
    (row.state === "Completed" && postprocStatus === "running"
      ? (postprocMessage ?? "Checking")
      : undefined);
  const isComplete = (item: ProgressEntry) => item.row.state === "Completed" && !workOn(item);
  /** Nothing is left that the user should see. */
  const isSettled = (item: ProgressEntry) =>
    isComplete(item) && !needsAttention(item.postprocStatus);
  const shown = $derived(
    items.find((i) => i.row.id === chosen) ?? items.find((i) => !isComplete(i)) ?? items[0] ?? null,
  );
  const shownId = $derived(shown?.row.id ?? null);

  /** What the title and the task bar say: what loads now, or else what the user has to know. */
  const summary = $derived.by((): Omit<ArrangeProgressArgs, "height"> => {
    const name = (some: ProgressEntry[]) =>
      some.length === 1 ? (some[0]?.row.filename ?? "") : `${some.length} downloads`;
    const moving = items.filter((i) => canPause(i.row) || workOn(i));
    if (moving.length > 0) {
      const sum = (of: (row: DownloadRow) => number) => moving.reduce((n, i) => n + of(i.row), 0);
      if (moving.some((i) => !i.row.totalBytes)) {
        return { title: `Downloading ${name(moving)}`, standing: "running" };
      }
      const total = sum((row) => row.totalBytes ?? 0);
      const percent = Math.floor(formatPercent(sum((row) => row.downloadedBytes), total));
      return { title: `${percent}% of ${name(moving)}`, percent, standing: "running" };
    }
    const failed = items.filter((i) => ["Failed", "AwaitingRefresh"].includes(i.row.state));
    if (failed.length > 0) return { title: `Stopped: ${name(failed)}`, standing: "failed" };
    const paused = items.filter((i) => i.row.state === "Paused");
    if (paused.length > 0) return { title: `Paused: ${name(paused)}`, standing: "paused" };
    return { title: `Complete: ${name(items)}`, standing: "done" };
  });

  function readDetails(): boolean {
    try {
      return localStorage.getItem(DETAILS_KEY) === "1";
    } catch {
      return false;
    }
  }

  function toggleDetails() {
    details = !details;
    try {
      localStorage.setItem(DETAILS_KEY, details ? "1" : "0");
    } catch {
      // It is only for this time then.
    }
  }

  let reading = false;
  let again = false;
  /** Reads the list. Events that come meanwhile cause only one more reading. */
  async function refresh() {
    again = true;
    if (reading) return;
    reading = true;
    while (again && !closed) {
      again = false;
      try {
        const now = await api.getProgressWindow();
        if (closed) return;
        const wasBusy = items.some((i) => !isComplete(i));
        // The speed comes only with the progress.
        const speeds = new Map(items.map(({ row }) => [row.id, row]));
        items = now.items.map((item) => {
          const before = speeds.get(item.row.id);
          if (item.row.state !== "Running" || before?.speedBps === undefined) return item;
          const { speedBps, etaSecs = null } = before;
          return { ...item, row: { ...item.row, speedBps, etaSecs } };
        });
        for (const { row, postprocStatus } of items) {
          if (postprocStatus !== "running") doing.delete(row.id);
        }
        stats = now.stats;
        closeWhenDone = now.closeWhenDone;
        shows = now.shows;
        applyTheme(now.theme);
        error = null;
        loaded = true;
        if (items.length === 0) void api.dismissProgress(null);
        else if (closeWhenDone && wasBusy && items.every(isSettled)) void api.dismissProgress(null);
      } catch (err) {
        error = messageOf(err, "The downloads could not be read.");
      }
    }
    reading = false;
  }

  async function act(id: string, action: CardAction) {
    if (busy.has(id)) return;
    busy.set(id, true);
    error = null;
    try {
      switch (action) {
        case "pause":
          await api.pauseDownload(id);
          break;
        case "resume":
          await api.resumeDownload(id);
          break;
        case "cancel":
          await api.cancelDownload(id);
          break;
        case "downdeck":
          await api.openDowndeck();
          break;
        // With these, the window has done its work for this file.
        case "open":
          await api.openFile(id);
          await api.dismissProgress(id);
          break;
        case "reveal":
          await api.revealInFolder(id);
          await api.dismissProgress(id);
          break;
        case "close":
          await api.dismissProgress(id);
          break;
      }
    } catch (err) {
      error = messageOf(err, "This did not work.");
    } finally {
      busy.delete(id);
    }
  }

  async function set(options: { closeWhenDone?: boolean; show?: boolean }) {
    error = null;
    try {
      await api.setProgressOptions(options);
      closeWhenDone = options.closeWhenDone ?? closeWhenDone;
      shows = options.show ?? shows;
    } catch (err) {
      error = messageOf(err, "This choice could not be saved.");
    }
  }

  async function run(send: () => Promise<void>, fallback: string) {
    error = null;
    try {
      await send();
      await refresh();
    } catch (err) {
      error = messageOf(err, fallback);
    }
  }

  // Rust sends the connections of this one only.
  $effect(() => {
    void api.setInspectedDownload(shownId).catch(() => {});
  });

  function measure() {
    if (content && options) height = content.offsetHeight + options.offsetHeight + DECK_HEIGHT;
  }
  $effect(() => {
    if (!content || !options || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(content);
    observer.observe(options);
    return () => observer.disconnect();
  });

  let sent = "";
  $effect(() => {
    if (!loaded || height === 0) return;
    const args: ArrangeProgressArgs = { height, ...summary };
    const text = JSON.stringify(args);
    if (text === sent) return;
    sent = text;
    void api.arrangeProgressWindow(args).catch(() => {});
  });

  onMount(async () => {
    // Before the first reading, so that no change is lost in between.
    const added = await Promise.all([
      api.onProgressWindowChanged(() => void refresh()),
      api.onDownloadEvent((event) => {
        if (event.type === "actions_changed" && event.status === "running" && event.message) {
          doing.set(event.id, event.message);
        } else {
          void refresh();
        }
      }),
      api.onResync(() => void refresh()),
      api.onThemeChanged(applyTheme),
      api.onShowProgressChanged((show) => (shows = show)),
      api.onSegments((payload) => {
        if (payload.id === shownId) segments = payload;
      }),
      api.onProgress((p) => {
        stats.globalBps = p.globalBps;
        for (const now of p.items) {
          const row = items.find((i) => i.row.id === now.id)?.row;
          if (!row) continue;
          row.downloadedBytes = now.downloadedBytes;
          // The size of a video is known only later.
          row.totalBytes = now.totalBytes ?? row.totalBytes;
          row.speedBps = now.speedBps;
          row.etaSecs = now.etaSecs;
          workers.set(now.id, now.activeWorkers);
        }
      }),
    ]).catch(() => [] as (() => void)[]);
    if (closed) return added.forEach((u) => u());
    unlisteners = added;
    await refresh();
    await tick();
    measure();
  });

  onDestroy(() => {
    closed = true;
    for (const u of unlisteners) u();
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === "Escape" && !e.defaultPrevented) void api.dismissProgress(null).catch(() => {});
  }}
/>

<div class="window">
  <main>
    <div bind:this={content}>
      {#each items as entry (entry.row.id)}
        {@const id = entry.row.id}
        <ProgressCard
          {entry}
          segments={segments?.id === id ? segments.segments : entry.segments}
          workers={workers.get(id)}
          doing={workOn(entry)}
          open={id === shownId}
          {details}
          busy={busy.has(id)}
          onOpen={() => (chosen = id)}
          onDetails={toggleDetails}
          onAction={(action) => void act(id, action)}
        />
      {/each}

      {#if error}<p class="message err" role="alert">{error}</p>{/if}
    </div>
  </main>

  {#if loaded}
    <div class="options" bind:this={options}>
      {#if shows}
        <label class="check">
          <input
            type="checkbox"
            role="switch"
            class="switch"
            checked={closeWhenDone}
            onchange={(e) => void set({ closeWhenDone: e.currentTarget.checked })}
          />
          <span>Close when done</span>
        </label>
        <button type="button" class="btn ghost small" onclick={() => void set({ show: false })}>
          Do not show again
        </button>
      {:else}
        <span class="hint" role="status">
          This window no longer opens by itself. Settings, General has the switch.
        </span>
        <button type="button" class="btn small" onclick={() => void set({ show: true })}>
          Undo
        </button>
      {/if}
    </div>
  {/if}

  <footer>
    <SpeedMeter
      {stats}
      active={stats.active > 0}
      disabled={!loaded}
      onSetSpeedLimit={(bps) =>
        void run(() => api.setSpeedLimit(bps), "The speed limit could not be changed.")}
    />
    <button
      type="button"
      class="main"
      onclick={() =>
        void run(() => api.openDowndeck(), "The window of Downdeck could not be opened.")}
    >
      Open Downdeck
      <Icon name="chevron-right" size={16} />
    </button>
  </footer>
  <span class="sr-only" role="status">{shown ? `${shown.row.filename}: ${shown.row.state}` : ""}</span>
</div>

<style>
  .window {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-surface);
  }
  main {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
  }
  .message {
    margin: 0 20px var(--sp-3);
  }
  .options {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    min-height: 40px;
    padding: 0 11px 0 20px;
    border-top: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
  }
  .options .check {
    color: var(--text-secondary);
  }
  footer {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    height: var(--deck-h);
    padding: 0 6px 0 10px;
    /* Visible only in forced colours, where every surface has the same colour. */
    border-top: var(--hairline) solid transparent;
    background: var(--deck-bg);
    color: var(--deck-text);
    --focus-ring: var(--deck-accent);
    --spark: var(--deck-accent);
  }
  .main {
    display: inline-flex;
    flex: none;
    align-items: center;
    gap: 6px;
    height: 32px;
    padding: 0 8px 0 12px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    white-space: nowrap;
    cursor: pointer;
  }
  .main:hover {
    background: var(--deck-hover);
  }
  .main:focus-visible {
    outline-offset: -2px;
  }
</style>
