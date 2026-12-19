<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { api } from "./lib/ipc";
  import { formatSpeed } from "./lib/format";
  import {
    createSelection,
    FrameProgressCoalescer,
    PAGE_SIZE,
    selectSingle,
    sortLoadedRows,
    WindowedRowCache,
    type SelectionState,
  } from "./lib/windowCache";
  import {
    DEFAULT_COLUMN_PREFS,
    type ColumnPref,
    type ConnectionState,
    type DensityPref,
    type DiscreteEventView,
    type DownloadRow,
    type DownloadState,
    type PortableStatus,
    type QueueFilter,
    type SortPref,
    type StatsView,
    type ThemePref,
  } from "./lib/types";
  import AddUrlDialog from "./lib/components/AddUrlDialog.svelte";
  import DownloadTable from "./lib/components/DownloadTable.svelte";
  import Icon, { type IconName } from "./lib/components/Icon.svelte";

  const QUEUE_FILTERS: { id: QueueFilter; label: string; icon: IconName }[] = [
    { id: "All", label: "All", icon: "layers" },
    { id: "Active", label: "Active", icon: "download" },
    { id: "Queued", label: "Queued", icon: "clock" },
    { id: "Paused", label: "Paused", icon: "pause" },
    { id: "AwaitingRefresh", label: "Awaiting Refresh", icon: "refresh" },
    { id: "Completed", label: "Completed", icon: "check" },
    { id: "Failed", label: "Failed", icon: "alert" },
  ];

  const cache = new WindowedRowCache();
  const coalescer = new FrameProgressCoalescer();

  let connection = $state<ConnectionState>({ state: "starting" });
  let portable = $state<PortableStatus | null>(null);
  let stats = $state<StatsView>({
    countsByState: {},
    countsByCategory: {},
    globalBps: 0,
    active: 0,
    queued: 0,
  });

  let rowOrder = $state<string[]>([]);
  let rowMap = $state<Map<string, DownloadRow>>(new Map());
  let totalForFilter = $state(0);
  let searchElapsedMs = $state<number | null>(null);

  let activeFilter = $state<QueueFilter>("All");
  let selectedCategories = $state<Set<string>>(new Set());
  let searchQuery = $state("");
  let activeSearch = $state("");

  let theme = $state<ThemePref>("system");
  let density = $state<DensityPref>("default");
  let sidebarCollapsed = $state(false);
  let columns = $state<ColumnPref[]>(DEFAULT_COLUMN_PREFS.map((c) => ({ ...c })));
  let sort = $state<SortPref>({ field: "createdAt", dir: "desc" });
  let silentMode = $state(false);

  let selection = $state<SelectionState>(createSelection());
  let focusedIndex = $state(0);

  let addOpen = $state(false);
  let addInitialUrl = $state("");
  let deleteConfirm = $state<{ ids: string[]; count: number } | null>(null);
  let undoToast = $state<{ message: string; ids: string[]; timer: ReturnType<typeof setTimeout> } | null>(null);
  let statusNotice = $state<string | null>(null);
  let liveAnnouncement = $state("");
  let lastLiveAt = 0;

  let searchInputEl = $state<HTMLInputElement | null>(null);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let rafId: number | null = null;
  let loadingMore = false;
  let unlisteners: (() => void)[] = [];

  let rowHeight = $derived(density === "compact" ? 34 : 36);
  let categories = $derived(
    Object.entries(stats.countsByCategory).sort((a, b) => a[0].localeCompare(b[0])),
  );
  let isPortable = $derived(
    portable?.portable === true ||
      (connection.state === "connected" && connection.portable === true),
  );
  let effectiveTotal = $derived(
    activeSearch.trim() ? totalForFilter : filterCount(activeFilter),
  );

  function filterCount(filter: QueueFilter): number {
    const s = stats.countsByState;
    if (filter === "All") {
      return Object.values(s).reduce((a, b) => a + b, 0);
    }
    if (filter === "Active") {
      return (
        (s.Running ?? 0) + (s.Probing ?? 0) + (s.Verifying ?? 0) + (s.Finalizing ?? 0)
      );
    }
    return s[filter] ?? 0;
  }

  function stateParamFor(filter: QueueFilter): DownloadState | undefined {
    switch (filter) {
      case "All":
        return undefined;
      case "Active":
        return "Running";
      default:
        return filter;
    }
  }

  function applyThemeAndDensity() {
    const root = document.documentElement;
    if (theme === "system") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
    root.setAttribute("data-density", density);
  }

  $effect(() => {
    applyThemeAndDensity();
  });

  function announce(msg: string) {
    const now = Date.now();
    if (now - lastLiveAt < 1000) return;
    lastLiveAt = now;
    liveAnnouncement = msg;
  }

  function showNotice(msg: string) {
    statusNotice = msg;
    setTimeout(() => {
      if (statusNotice === msg) statusNotice = null;
    }, 3000);
  }

  function syncCacheView() {
    rowOrder = [...cache.order];
    rowMap = new Map(cache.rows);
  }

  function scheduleProgressFlush() {
    if (rafId !== null) return;
    rafId = requestAnimationFrame(() => {
      rafId = null;
      const updates = coalescer.drain();
      if (updates.length === 0) return;
      stats = { ...stats, globalBps: coalescer.lastGlobalBps };
      const touched = cache.applyProgress(updates);
      if (touched.length > 0) {
        rowMap = new Map(cache.rows);
      }
    });
  }

  async function loadStats() {
    try {
      stats = await api.getStats();
    } catch {
      // Disconnected banner handles unreachable daemon.
    }
  }

  async function loadInitialList() {
    if (activeSearch.trim()) {
      await runSearch(activeSearch, 0);
      return;
    }
    searchElapsedMs = null;
    try {
      const cat = selectedCategories.size === 1 ? Array.from(selectedCategories)[0] : undefined;
      const st = stateParamFor(activeFilter);
      const args: { state?: DownloadState; category?: string; limit?: number } = {
        limit: PAGE_SIZE,
      };
      if (st !== undefined) args.state = st;
      if (cat !== undefined) args.category = cat;
      const page = await api.listDownloads(args);
      const sorted = sortLoadedRows(page.items, sort);
      cache.reset(sorted, page.nextCursor);
      totalForFilter = filterCount(activeFilter);
      syncCacheView();
    } catch {
      // Keep existing cache intact when unreachable.
    }
  }

  async function runSearch(query: string, offset: number) {
    try {
      const res = await api.searchHistory({
        query,
        limit: 200,
        offset,
      });
      searchElapsedMs = res.elapsedMs;
      totalForFilter = res.totalEstimate;
      const sorted = sortLoadedRows(res.items, sort);
      if (offset === 0) cache.reset(sorted, null);
      else cache.appendPage(sorted, null);
      syncCacheView();
    } catch {
      // Leave current results visible.
    }
  }

  async function loadMore() {
    if (loadingMore || activeSearch.trim() || !cache.nextCursor) return;
    loadingMore = true;
    try {
      const cat = selectedCategories.size === 1 ? Array.from(selectedCategories)[0] : undefined;
      const st = stateParamFor(activeFilter);
      const args: { state?: DownloadState; category?: string; limit?: number; cursor?: string } = {
        limit: PAGE_SIZE,
        cursor: cache.nextCursor,
      };
      if (st !== undefined) args.state = st;
      if (cat !== undefined) args.category = cat;
      const page = await api.listDownloads(args);
      cache.appendPage(page.items, page.nextCursor);
      syncCacheView();
    } finally {
      loadingMore = false;
    }
  }

  function handleSearchInput(val: string) {
    searchQuery = val;
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      activeSearch = val;
      void loadInitialList();
    }, 120);
  }

  function persistPrefs(patch: Parameters<typeof api.updateUiPreferences>[0]) {
    void api.updateUiPreferences(patch).catch(() => {});
  }

  function selectQueueFilter(filter: QueueFilter) {
    activeFilter = filter;
    activeSearch = "";
    searchQuery = "";
    selection = createSelection();
    focusedIndex = 0;
    void loadInitialList();
  }

  function toggleCategory(cat: string, multi: boolean) {
    const next = new SvelteSet<string>(multi ? selectedCategories : []);
    if (next.has(cat)) next.delete(cat);
    else next.add(cat);
    selectedCategories = next;
    void loadInitialList();
  }

  function cycleTheme() {
    theme = theme === "system" ? "light" : theme === "light" ? "dark" : "system";
    persistPrefs({ theme });
  }

  function toggleDensity() {
    density = density === "default" ? "compact" : "default";
    persistPrefs({ density });
  }

  function toggleSidebar() {
    sidebarCollapsed = !sidebarCollapsed;
    persistPrefs({ sidebarCollapsed });
  }

  function handleSortChange(next: SortPref) {
    sort = next;
    persistPrefs({ sort });
    const loaded = cache.order
      .map((id) => cache.rows.get(id))
      .filter((r): r is DownloadRow => Boolean(r));
    if (loaded.length <= PAGE_SIZE) {
      cache.reset(sortLoadedRows(loaded, next), cache.nextCursor);
      syncCacheView();
    } else {
      void loadInitialList();
    }
  }

  function handleColumnsChange(next: ColumnPref[]) {
    columns = next;
    persistPrefs({ columns: next });
  }

  async function retryConnection() {
    connection = await api.retryDaemon();
    if (connection.state === "connected") {
      await Promise.all([loadStats(), loadInitialList()]);
    }
  }

  async function handleAddUrl(args: { url: string; destDir?: string; startPaused?: boolean }) {
    const res = await api.addUrl(args);
    if (res.duplicateOf) {
      showNotice("Already in history — added with duplicate warning.");
    }
    await Promise.all([loadStats(), loadInitialList()]);
  }

  function focusedOrSelectedIds(): string[] {
    if (selection.allMatching) {
      return rowOrder.filter((id) => !selection.excludedIds.has(id));
    }
    if (selection.ids.size > 0) return Array.from(selection.ids);
    const id = rowOrder[focusedIndex];
    return id ? [id] : [];
  }

  async function togglePause(row: DownloadRow) {
    try {
      if (row.state === "Paused" || row.state === "Failed" || row.state === "AwaitingRefresh") {
        await api.resumeDownload(row.id);
      } else if (row.state !== "Completed" && row.state !== "Cancelled") {
        await api.pauseDownload(row.id);
      }
      await loadStats();
    } catch {
      showNotice("Action failed.");
    }
  }

  async function resumeSelected() {
    const ids = focusedOrSelectedIds();
    for (const id of ids) {
      await api.resumeDownload(id).catch(() => {});
    }
    await loadStats();
  }

  async function pauseSelected() {
    const ids = focusedOrSelectedIds();
    for (const id of ids) {
      await api.pauseDownload(id).catch(() => {});
    }
    await loadStats();
  }

  async function pauseAll() {
    try {
      const { affected } = await api.pauseAll();
      announce(`Paused ${affected} downloads`);
      await Promise.all([loadStats(), loadInitialList()]);
    } catch {
      showNotice("Pause all failed.");
    }
  }

  async function resumeAll() {
    try {
      const { affected } = await api.resumeAll();
      announce(`Resumed ${affected} downloads`);
      await Promise.all([loadStats(), loadInitialList()]);
    } catch {
      showNotice("Resume all failed.");
    }
  }

  async function cancelOne(row: DownloadRow) {
    await api.cancelDownload(row.id, true).catch(() => {});
    await Promise.all([loadStats(), loadInitialList()]);
  }

  function requestDelete(ids: string[], deleteFile: boolean) {
    if (deleteFile) {
      deleteConfirm = { ids, count: ids.length };
      return;
    }
    // Optimistically remove from visible list; commit to daemon after 8 s unless Undone.
    if (undoToast) {
      clearTimeout(undoToast.timer);
      for (const oldId of undoToast.ids) {
        void api.deleteDownload(oldId).catch(() => {});
      }
    }
    const idSet = new Set(ids);
    const remaining = cache.order
      .filter((id) => !idSet.has(id))
      .map((id) => cache.rows.get(id))
      .filter((r): r is DownloadRow => Boolean(r));
    cache.reset(remaining, cache.nextCursor);
    syncCacheView();
    selection = createSelection();

    const timer = setTimeout(() => {
      for (const id of ids) {
        void api.deleteDownload(id).catch(() => {});
      }
      undoToast = null;
      void loadStats();
    }, 8000);
    undoToast = {
      message: ids.length === 1 ? "Removed 1 item from list" : `Removed ${ids.length} items from list`,
      ids,
      timer,
    };
  }

  function undoDelete() {
    if (!undoToast) return;
    clearTimeout(undoToast.timer);
    undoToast = null;
    void loadInitialList();
  }

  async function confirmDeleteFiles() {
    if (!deleteConfirm) return;
    const ids = deleteConfirm.ids;
    deleteConfirm = null;
    for (const id of ids) {
      await api.cancelDownload(id, true).catch(() => {});
      await api.deleteDownload(id).catch(() => {});
    }
    selection = createSelection();
    await Promise.all([loadStats(), loadInitialList()]);
  }

  async function copyUrls(rows: DownloadRow[]) {
    const text = rows.map((r) => r.url).join("\n");
    try {
      await navigator.clipboard.writeText(text);
      showNotice(rows.length === 1 ? "Copied URL" : `Copied ${rows.length} URLs`);
    } catch {
      showNotice("Clipboard unavailable.");
    }
  }

  function handleInspect(row: DownloadRow) {
    const idx = cache.indexOf(row.id);
    if (idx >= 0) {
      focusedIndex = idx;
      selection = selectSingle(row.id, idx);
    }
    announce(`Selected ${row.filename} (${row.state})`);
  }

  function handleDiscreteEvent(evt: DiscreteEventView) {
    if (evt.type === "state_changed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = evt.to;
        rowMap = new Map(cache.rows);
      }
      void loadStats();
    } else if (evt.type === "completed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = "Completed";
        existing.downloadedBytes = evt.totalBytes;
        existing.totalBytes = evt.totalBytes;
        rowMap = new Map(cache.rows);
        announce(`${existing.filename} completed`);
      }
      void loadStats();
    } else if (evt.type === "download_failed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = "Failed";
        existing.errorCode = evt.code;
        rowMap = new Map(cache.rows);
        announce(`${existing.filename} failed`);
      }
      void loadStats();
    } else if (evt.type === "smart_refresh_required") {
      const existing = cache.rows.get(evt.downloadId);
      if (existing) {
        existing.state = "AwaitingRefresh";
        rowMap = new Map(cache.rows);
      }
      announce(`${evt.filename} needs refresh`);
      void loadStats();
    }
  }

  function handleGlobalKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const tag = (e.target as HTMLElement | null)?.tagName ?? "";
    const inInput = tag === "INPUT" || tag === "TEXTAREA";

    if (mod && e.key.toLowerCase() === "b") {
      e.preventDefault();
      toggleSidebar();
    } else if (mod && e.key.toLowerCase() === "f") {
      e.preventDefault();
      searchInputEl?.focus();
    } else if (mod && e.key.toLowerCase() === "n") {
      e.preventDefault();
      addInitialUrl = "";
      addOpen = true;
    } else if (mod && e.shiftKey && e.key.toLowerCase() === "p") {
      e.preventDefault();
      void pauseAll();
    } else if (mod && e.shiftKey && e.key.toLowerCase() === "r") {
      e.preventDefault();
      void resumeAll();
    } else if (mod && e.key.toLowerCase() === "v" && !inInput && !addOpen) {
      void navigator.clipboard
        ?.readText()
        .then((text) => {
          const trimmed = text.trim();
          if (/^https?:\/\//i.test(trimmed)) {
            addInitialUrl = trimmed;
            addOpen = true;
          }
        })
        .catch(() => {});
    }
  }

  onMount(async () => {
    try {
      const [conn, port, prefs, pending] = await Promise.all([
        api.getConnectionState(),
        api.getPortableStatus(),
        api.getUiPreferences(),
        api.takePendingUrls(),
      ]);
      connection = conn;
      portable = port;
      theme = prefs.theme;
      density = prefs.density;
      sidebarCollapsed = prefs.sidebarCollapsed;
      if (prefs.columns.length > 0) columns = prefs.columns;
      sort = prefs.sort;
      silentMode = prefs.silentMode;
      if (pending[0]) {
        addInitialUrl = pending[0];
        addOpen = true;
      }
      if (conn.state === "connected") {
        await Promise.all([loadStats(), loadInitialList()]);
      }
    } catch {
      // Running in non-Tauri preview or daemon not yet ready.
    }

    const subs = await Promise.all([
      api.onConnectionState((s) => {
        connection = s;
        if (s.state === "connected") {
          void Promise.all([loadStats(), loadInitialList()]);
        }
      }),
      api.onSilentModeChanged((val) => {
        silentMode = val;
      }),
      api.onExternalUrls((urls) => {
        if (urls[0]) {
          addInitialUrl = urls[0];
          addOpen = true;
        }
      }),
      api.onProgress((payload) => {
        coalescer.push(payload);
        scheduleProgressFlush();
      }),
      api.onDownloadEvent((evt) => {
        handleDiscreteEvent(evt);
      }),
      api.onResync((payload) => {
        coalescer.clear();
        stats = payload.stats;
        if (!activeSearch.trim() && activeFilter === "All" && selectedCategories.size === 0) {
          cache.reset(sortLoadedRows(payload.items, sort), payload.nextCursor);
          totalForFilter = filterCount("All");
          syncCacheView();
        }
      }),
    ]).catch(() => [] as (() => void)[]);

    unlisteners = subs;
  });

  onDestroy(() => {
    if (rafId !== null) cancelAnimationFrame(rafId);
    if (searchTimer) clearTimeout(searchTimer);
    if (undoToast) clearTimeout(undoToast.timer);
    for (const unlisten of unlisteners) unlisten();
  });
</script>

<svelte:window onkeydown={handleGlobalKeydown} />

<div class="shell" data-silent={silentMode}>
  <nav
    class="sidebar"
    class:collapsed={sidebarCollapsed}
    aria-label="Queue filters and categories"
  >
    <div class="sidebar-top">
      {#if !sidebarCollapsed}
        <span class="brand">EASY DOWNLOAD</span>
      {/if}
      <button
        type="button"
        class="icon-btn"
        aria-label={sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar"}
        title="Toggle sidebar (Ctrl+B)"
        onclick={toggleSidebar}
      >
        <Icon name="sidebar" size={16} />
      </button>
    </div>

    <div class="nav-group" role="list">
      {#if !sidebarCollapsed}
        <div class="group-label">Queue</div>
      {/if}
      {#each QUEUE_FILTERS as f (f.id)}
        {@const active = activeFilter === f.id && !activeSearch.trim()}
        {@const count = filterCount(f.id)}
        <button
          type="button"
          class="nav-item"
          class:active
          class:warn={f.id === "AwaitingRefresh" && count > 0}
          aria-current={active ? "true" : undefined}
          title={sidebarCollapsed ? `${f.label} (${count})` : undefined}
          onclick={() => selectQueueFilter(f.id)}
        >
          <Icon name={f.icon} size={15} />
          {#if !sidebarCollapsed}
            <span class="nav-label">{f.label}</span>
            <span class="num nav-count">{count.toLocaleString()}</span>
          {/if}
        </button>
      {/each}
    </div>

    {#if !sidebarCollapsed && categories.length > 0}
      <div class="nav-group">
        <div class="group-label">Categories</div>
        <div class="chips">
          {#each categories as [cat, count] (cat)}
            <button
              type="button"
              class="chip"
              class:active={selectedCategories.has(cat)}
              onclick={(e) => toggleCategory(cat, e.ctrlKey || e.metaKey)}
            >
              <span>{cat}</span>
              <span class="num chip-count">{count.toLocaleString()}</span>
            </button>
          {/each}
        </div>
      </div>
    {/if}

    <div class="sidebar-footer">
      {#if connection.state === "connected"}
        <div
          class="pill ok"
          title={`Daemon v${connection.daemonVersion}`}
        >
          <span class="dot" aria-hidden="true">●</span>
          {#if !sidebarCollapsed}<span>Connected</span>{/if}
        </div>
      {:else if connection.state === "starting"}
        <div class="pill info">
          <span class="dot" aria-hidden="true">◐</span>
          {#if !sidebarCollapsed}<span>Starting…</span>{/if}
        </div>
      {:else}
        <button
          type="button"
          class="pill err"
          title={connection.reason}
          onclick={retryConnection}
        >
          <span class="dot" aria-hidden="true">○</span>
          {#if !sidebarCollapsed}<span>Disconnected — Retry</span>{/if}
        </button>
      {/if}

      {#if isPortable && !sidebarCollapsed}
        <div class="portable-badge" title={portable?.dataDir ?? "Portable mode"}>
          Portable
        </div>
      {/if}
    </div>
  </nav>

  <div class="content">
    <header class="toolbar">
      <div class="toolbar-actions">
        <button
          type="button"
          class="btn primary"
          onclick={() => {
            addInitialUrl = "";
            addOpen = true;
          }}
        >
          <Icon name="plus" size={14} />
          <span>Add URL</span>
        </button>
        <button type="button" class="btn secondary" onclick={resumeSelected}>
          <Icon name="play" size={14} />
          <span>Resume</span>
        </button>
        <button type="button" class="btn secondary" onclick={pauseSelected}>
          <Icon name="pause" size={14} />
          <span>Pause</span>
        </button>
        <button type="button" class="btn secondary" onclick={pauseAll}>
          <Icon name="pause-circle" size={14} />
          <span>Pause all</span>
        </button>
      </div>

      <div class="toolbar-right">
        <div class="search-wrap">
          <Icon name="search" size={14} />
          <input
            bind:this={searchInputEl}
            type="search"
            value={searchQuery}
            placeholder="Search history (Ctrl+F)"
            aria-label="Search history"
            oninput={(e) => handleSearchInput((e.currentTarget as HTMLInputElement).value)}
          />
          {#if searchElapsedMs !== null}
            <span class="num search-ms" title="FTS5 query time">{searchElapsedMs} ms</span>
          {/if}
        </div>
        <button
          type="button"
          class="icon-btn"
          aria-label={density === "compact" ? "Switch to default row density" : "Switch to compact row density"}
          title={`Row density: ${density}`}
          onclick={toggleDensity}
        >
          <Icon name="layers" size={15} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label={`Theme: ${theme}. Click to cycle.`}
          title={`Theme: ${theme}`}
          onclick={cycleTheme}
        >
          <Icon name={theme === "dark" ? "moon" : "sun"} size={15} />
        </button>
      </div>
    </header>

    {#if connection.state === "disconnected"}
      <div class="banner err" role="alert">
        <span>Daemon disconnected: {connection.reason}</span>
        <button type="button" class="btn secondary small" onclick={retryConnection}>Retry</button>
      </div>
    {:else if statusNotice}
      <div class="banner info" role="status">{statusNotice}</div>
    {/if}

    <main class="main">
      <DownloadTable
        {rowOrder}
        {rowMap}
        totalCount={effectiveTotal}
        {rowHeight}
        {columns}
        {sort}
        {selection}
        {focusedIndex}
        emptyMessage={activeSearch.trim()
          ? `No downloads match “${activeSearch.trim()}”`
          : "No downloads yet — Press Ctrl+V to add a URL from the clipboard"}
        onSelectionChange={(next) => (selection = next)}
        onFocusIndexChange={(idx) => (focusedIndex = idx)}
        onSortChange={handleSortChange}
        onColumnsChange={handleColumnsChange}
        onNeedMore={() => void loadMore()}
        onTogglePause={(row) => void togglePause(row)}
        onDelete={requestDelete}
        onCancel={(row) => void cancelOne(row)}
        onCopyUrls={(rows) => void copyUrls(rows)}
        onInspect={handleInspect}
      />

      {#if undoToast}
        <div class="toast" role="status">
          <span>{undoToast.message}</span>
          <button type="button" class="btn secondary small" onclick={undoDelete}>Undo</button>
        </div>
      {/if}
    </main>

    <footer class="status-bar">
      <span class="num">↓ {formatSpeed(stats.globalBps)}</span>
      <span aria-hidden="true">·</span>
      <span class="num">{stats.active} active</span>
      <span aria-hidden="true">·</span>
      <span class="num">{stats.queued} queued</span>
      {#if isPortable}
        <span aria-hidden="true">·</span>
        <span>Portable</span>
      {/if}
    </footer>
  </div>
</div>

<div class="sr-only" aria-live="polite">{liveAnnouncement}</div>

<AddUrlDialog
  open={addOpen}
  initialUrl={addInitialUrl}
  onClose={() => (addOpen = false)}
  onSubmit={handleAddUrl}
  onPickDirectory={async () => (await api.pickDirectory()).path}
/>

{#if deleteConfirm}
  <div class="scrim" role="presentation" onclick={() => (deleteConfirm = null)}>
    <div
      class="confirm-dialog"
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="del-title"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") deleteConfirm = null;
      }}
    >
      <h2 id="del-title">
        Delete {deleteConfirm.count} {deleteConfirm.count === 1 ? "file" : "files"} from disk?
      </h2>
      <p>This cancels any active transfer and removes the history entry.</p>
      <div class="confirm-actions">
        <button type="button" class="btn secondary" onclick={() => (deleteConfirm = null)}>
          Cancel
        </button>
        <button type="button" class="btn danger" onclick={confirmDeleteFiles}>Delete</button>
      </div>
    </div>
  </div>
{/if}

<style>
  .shell {
    display: flex;
    width: 100%;
    height: 100%;
    background: var(--bg-app);
  }
  .sidebar {
    width: var(--sidebar-w);
    flex-shrink: 0;
    background: var(--bg-app);
    border-right: var(--hairline) solid var(--line-hairline);
    display: flex;
    flex-direction: column;
    transition: width var(--t-ui) ease-out;
  }
  .sidebar.collapsed {
    width: var(--sidebar-rail-w);
  }
  .sidebar-top {
    height: var(--toolbar-h);
    padding: 0 var(--sp-2);
    display: flex;
    align-items: center;
    justify-content: space-between;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .brand {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    letter-spacing: 0.02em;
    white-space: nowrap;
  }
  .nav-group {
    padding: var(--sp-2) var(--sp-1);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .group-label {
    padding: var(--sp-1) var(--sp-2);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
  }
  .nav-item {
    position: relative;
    height: 28px;
    padding: 0 var(--sp-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
    color: var(--text-primary);
    cursor: pointer;
    text-align: left;
  }
  .nav-item:hover {
    background: var(--bg-hover);
  }
  .nav-item.active {
    background: var(--bg-selected);
    font-weight: var(--fw-semibold);
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .nav-item.warn {
    color: var(--status-warning);
  }
  .nav-label {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nav-count {
    font-size: var(--fs-xs);
    color: var(--text-muted);
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
    padding: 0 var(--sp-1);
  }
  .chip {
    height: 24px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    font-size: var(--fs-xs);
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    cursor: pointer;
  }
  .chip.active {
    background: var(--bg-selected);
    border-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .chip-count {
    color: var(--text-muted);
  }
  .sidebar-footer {
    margin-top: auto;
    padding: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }
  .pill {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 4px var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    background: transparent;
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    min-height: 24px;
  }
  .pill.ok {
    color: var(--status-success);
  }
  .pill.info {
    color: var(--status-info);
  }
  .pill.err {
    color: var(--status-danger);
    cursor: pointer;
    text-align: left;
  }
  .pill.err:hover {
    background: var(--bg-hover);
  }
  .portable-badge {
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    color: var(--text-secondary);
    padding: 2px var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    width: fit-content;
  }
  .content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .toolbar {
    height: var(--toolbar-h);
    padding: 0 var(--sp-3);
    background: var(--bg-app);
    border-bottom: var(--hairline) solid var(--line-hairline);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .toolbar-actions,
  .toolbar-right {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .search-wrap {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    height: 28px;
    padding: 0 var(--sp-2);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    color: var(--text-secondary);
  }
  .search-wrap input {
    border: 0;
    background: transparent;
    width: 180px;
    font-size: var(--fs-sm);
    color: var(--text-primary);
    outline: none;
  }
  .search-ms {
    font-size: var(--fs-xs);
    color: var(--text-muted);
    white-space: nowrap;
  }
  .btn {
    height: 28px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    cursor: pointer;
    white-space: nowrap;
    min-width: 24px;
  }
  .btn.small {
    height: 24px;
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
    color: #ffffff;
  }
  .icon-btn {
    width: 28px;
    height: 28px;
    border: var(--hairline) solid transparent;
    border-radius: var(--radius-sm);
    background: transparent;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .icon-btn:hover {
    background: var(--bg-hover);
  }
  .banner {
    min-height: 32px;
    padding: 4px var(--sp-3);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .banner.err {
    background: var(--bg-subtle);
    color: var(--status-danger);
  }
  .banner.info {
    background: var(--bg-subtle);
    color: var(--status-info);
  }
  .main {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    position: relative;
  }
  .toast {
    position: absolute;
    bottom: var(--sp-3);
    right: var(--sp-3);
    z-index: 30;
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    font-size: var(--fs-sm);
  }
  .status-bar {
    height: var(--status-h);
    padding: 0 var(--sp-3);
    background: var(--bg-app);
    border-top: var(--hairline) solid var(--line-hairline);
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 50;
  }
  .confirm-dialog {
    width: min(420px, 90vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
  }
  .confirm-dialog h2 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .confirm-dialog p {
    margin: 0 0 var(--sp-4);
    font-size: var(--fs-sm);
    color: var(--text-secondary);
  }
  .confirm-actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
</style>
