<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { SvelteMap, SvelteSet } from "svelte/reactivity";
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
    type AddUrlArgs,
    type ColumnPref,
    type ConnectionState,
    type DensityPref,
    type DiscreteEventView,
    type DownloadDetailView,
    type DownloadRow,
    type DownloadState,
    type InspectedSegmentsPayload,
    type PortableStatus,
    type PowerCountdownPayload,
    type QueueFilter,
    type RoutingRuleDto,
    type ScheduleConfigDto,
    type SessionPowerAction,
    type SettingsViewDto,
    type SortPref,
    type StatsView,
    type ThemePref,
  } from "./lib/types";
  import AddUrlDialog from "./lib/components/AddUrlDialog.svelte";
  import CommandPalette, { type PaletteCommand } from "./lib/components/CommandPalette.svelte";
  import DownloadTable from "./lib/components/DownloadTable.svelte";
  import BrandMark from "./lib/brand/BrandMark.svelte";
  import Icon from "./lib/brand/Icon.svelte";
  import type { IconName } from "./lib/brand/icons";
  import InspectorDrawer from "./lib/components/InspectorDrawer.svelte";
  import RefreshDialog from "./lib/components/RefreshDialog.svelte";
  import HandoffDialog from "./lib/components/HandoffDialog.svelte";
  import RelinkDialog from "./lib/components/RelinkDialog.svelte";
  import PowerCountdownModal from "./lib/components/PowerCountdownModal.svelte";
  import SettingsModal, { type SettingsTab } from "./lib/components/SettingsModal.svelte";

  const QUEUE_FILTERS: { id: QueueFilter; label: string; icon: IconName }[] = [
    { id: "All", label: "All", icon: "layers" },
    { id: "Active", label: "Active", icon: "download" },
    { id: "Queued", label: "Queued", icon: "clock" },
    { id: "Paused", label: "Paused", icon: "pause" },
    { id: "AwaitingRefresh", label: "Awaiting Refresh", icon: "refresh" },
    { id: "Completed", label: "Completed", icon: "check" },
    { id: "Failed", label: "Failed", icon: "alert" },
  ];

  const ACTIVE_STATES = new Set<DownloadState>(["Running", "Probing", "Verifying", "Finalizing"]);

  const cache = new WindowedRowCache();
  const coalescer = new FrameProgressCoalescer();
  const rowMap = new SvelteMap<string, DownloadRow>();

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
  let totalForFilter = $state(0);
  let searchElapsedMs = $state<number | null>(null);

  let activeFilter = $state<QueueFilter>("All");
  let selectedCategories = $state<Set<string>>(new Set());
  let searchQuery = $state("");
  let activeSearch = $state("");

  let theme = $state<ThemePref>("system");
  let density = $state<DensityPref>("default");
  let sidebarCollapsed = $state(false);
  let drawerOpen = $state(false);
  let drawerHeight = $state(280);
  let drawerDock = $state<"bottom" | "right">("bottom");
  let dropBasketEnabled = $state(false);
  let recentCommandIds = $state<string[]>([]);
  let columns = $state<ColumnPref[]>(DEFAULT_COLUMN_PREFS.map((c) => ({ ...c })));
  let sort = $state<SortPref>({ field: "createdAt", dir: "desc" });
  let silentMode = $state(false);
  let clipboardMonitor = $state(false);
  let mediaPlayerPath = $state<string | null>(null);
  let sessionPowerAction = $state<SessionPowerAction>("none");
  let powerCountdown = $state<PowerCountdownPayload | null>(null);
  let clipboardPromptUrl = $state<string | null>(null);

  let selection = $state<SelectionState>(createSelection());
  let focusedIndex = $state(0);
  let viewportWidth = $state(typeof window !== "undefined" ? window.innerWidth : 1200);

  let inspectedId = $state<string | null>(null);
  let inspectedDetail = $state<DownloadDetailView | null>(null);
  let inspectedSegments = $state<InspectedSegmentsPayload | null>(null);
  let sessionLogs = new SvelteMap<string, string[]>();

  let addOpen = $state(false);
  let addInitialUrl = $state("");
  let paletteOpen = $state(false);
  let settingsOpen = $state(false);
  let settingsTab = $state<SettingsTab>("general");
  let daemonSettings = $state<SettingsViewDto>({
    defaultDestDir: "",
    maxConcurrentDownloads: 4,
    defaultMaxConnsPerDownload: 8,
    writeBufferMb: 16,
    globalMaxBps: null,
    http3Mode: "auto",
    overwriteExisting: false,
    sqliteSynchronousFull: false,
    pauseOnMetered: false,
  });
  let routingRules = $state<RoutingRuleDto[]>([]);
  let scheduleConfig = $state<ScheduleConfigDto>({
    enabled: false,
    slots: Array.from({ length: 168 }, () => ({ mode: "unlimited" })),
    adaptive: {
      enabled: false,
      spikeThresholdMs: 50,
      minFloorBps: 256 * 1024,
      detectFullscreen: false,
    },
  });
  let refreshTarget = $state<DownloadRow | null>(null);
  let relinkTarget = $state<DownloadRow | null>(null);
  let handoffTarget = $state<DownloadRow | null>(null);
  let deleteConfirm = $state<{ ids: string[]; count: number } | null>(null);
  let undoToast = $state<{ message: string; ids: string[]; timer: ReturnType<typeof setTimeout> } | null>(null);
  let toasts = $state<{ id: number; message: string; tone: "info" | "ok" | "err"; timer: ReturnType<typeof setTimeout> }[]>([]);
  let toastSeq = 0;
  let meteredOffer = $state(false);
  let meteredOfferSeen = true;
  let meteredTimer: ReturnType<typeof setInterval> | null = null;
  let statusNotice = $state<string | null>(null);
  let liveAnnouncement = $state("");
  let lastLiveAt = 0;

  let searchInputEl = $state<HTMLInputElement | null>(null);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let rafId: number | null = null;
  let loadingMore = false;
  let refetchingEvicted = false;
  let unlisteners: (() => void)[] = [];

  let rowHeight = $derived(density === "compact" ? 34 : 36);
  let effectiveDock = $derived<"bottom" | "right">(
    viewportWidth >= 1400 || drawerDock === "right" ? "right" : "bottom",
  );
  let inspectedRow = $derived(inspectedId ? (rowMap.get(inspectedId) ?? null) : null);
  let inspectedLogs = $derived(inspectedId ? (sessionLogs.get(inspectedId) ?? []) : []);
  let drawerBottomPadding = $derived(
    drawerOpen && inspectedRow && effectiveDock === "bottom" ? drawerHeight : 0,
  );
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
      case "Active":
        // Active includes Running + Probing + Verifying + Finalizing (filtered in matchesClientFilters).
        return undefined;
      default:
        return filter;
    }
  }

  function matchesClientFilters(row: DownloadRow): boolean {
    if (activeFilter === "Active" && !ACTIVE_STATES.has(row.state)) return false;
    if (selectedCategories.size > 1 && !selectedCategories.has(row.category)) return false;
    return true;
  }

  function pushLog(id: string, entry: string) {
    const existing = sessionLogs.get(id) ?? [];
    const next = [...existing, `${new Date().toLocaleTimeString()} ${entry}`].slice(-40);
    sessionLogs.set(id, next);
  }

  function pushToast(message: string, tone: "info" | "ok" | "err" = "info") {
    if (silentMode) return;
    const id = ++toastSeq;
    const timer = setTimeout(() => {
      toasts = toasts.filter((t) => t.id !== id);
    }, 5000);
    const next = [...toasts, { id, message, tone, timer }];
    if (next.length > 3) {
      const evicted = next.shift();
      if (evicted) clearTimeout(evicted.timer);
    }
    toasts = next;
  }

  function dismissAllToasts() {
    for (const t of toasts) clearTimeout(t.timer);
    toasts = [];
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
    // Reconcile SvelteMap keys in place without cloning unchanged row objects.
    for (const existingKey of Array.from(rowMap.keys())) {
      if (!cache.rows.has(existingKey)) rowMap.delete(existingKey);
    }
    for (const [id, row] of cache.rows) {
      if (rowMap.get(id) !== row) rowMap.set(id, row);
    }
  }

  function scheduleProgressFlush() {
    if (rafId !== null) return;
    rafId = requestAnimationFrame(() => {
      rafId = null;
      const tFlushStart =
        document.documentElement.dataset.benchUi === "1" ? performance.now() : 0;
      const updates = coalescer.drain();
      if (updates.length === 0) return;
      stats = { ...stats, globalBps: coalescer.lastGlobalBps };
      const touched = cache.applyProgress(updates);
      // Patch ONLY active changed rows inside SvelteMap (zero full-Map cloning at 10 Hz).
      for (const id of touched) {
        const updated = cache.rows.get(id);
        if (updated) rowMap.set(id, { ...updated });
      }
      if (document.documentElement.dataset.benchUi === "1") {
        const bench = window as unknown as {
          __downdeckBenchFlushSamples?: number[];
          __downdeckBenchRunFlush50?: () => number;
        };
        if (!bench.__downdeckBenchRunFlush50) {
          bench.__downdeckBenchRunFlush50 = () => {
            const ids = cache.order.slice(0, 50);
            const synthetic = ids.map((id, i) => ({
              id,
              downloadedBytes: 1024 * (i + 1),
              totalBytes: 1_048_576,
              speedBps: 2_000_000 + i * 1000,
              etaSecs: 5,
              activeWorkers: 4,
              protocol: "H2",
            }));
            const t0 = performance.now();
            const changed = cache.applyProgress(synthetic);
            for (const id of changed) {
              const updated = cache.rows.get(id);
              if (updated) rowMap.set(id, { ...updated });
            }
            return performance.now() - t0;
          };
        }
        if (bench.__downdeckBenchFlushSamples && updates.length > 0) {
          bench.__downdeckBenchFlushSamples.push(performance.now() - tFlushStart);
        }
      }
    });
  }

  function handleVisibleRangeChange(start: number, end: number, viewportRows: number) {
    const pinned = new SvelteSet<string>(selection.ids);
    const focusedId = rowOrder[focusedIndex];
    if (focusedId) pinned.add(focusedId);
    if (inspectedId) pinned.add(inspectedId);

    const evicted = cache.evictOutside(start, end, viewportRows, pinned);
    if (evicted > 0) {
      for (const existingKey of Array.from(rowMap.keys())) {
        if (!cache.rows.has(existingKey)) rowMap.delete(existingKey);
      }
    }

    // If user scrolled back into a previously evicted range, restore from daemon once.
    if (!refetchingEvicted && !activeSearch.trim()) {
      for (let i = start; i <= end; i += 1) {
        const id = rowOrder[i];
        if (id && !cache.rows.has(id)) {
          refetchingEvicted = true;
          void loadInitialList().finally(() => {
            refetchingEvicted = false;
          });
          break;
        }
      }
    }
  }

  async function loadStats() {
    try {
      stats = await api.getStats();
    } catch {
      // Disconnected banner handles unreachable daemon.
      return;
    }
    await maybeOfferMeteredPause();
  }

  /** The first metered connection during a download: suggests the setting, once and never again. */
  async function maybeOfferMeteredPause() {
    if (meteredOfferSeen || stats.meteredStatus !== "metered" || stats.active === 0) return;
    if (document.visibilityState !== "visible") return;
    meteredOfferSeen = true;
    try {
      if ((await api.getSettings()).pauseOnMetered) {
        meteredOfferSeen = false;
        return;
      }
    } catch {
      meteredOfferSeen = false;
      return;
    }
    // Remembered when it is shown, so that a restart does not repeat it either.
    persistPrefs({ meteredOfferSeen: true });
    meteredOffer = true;
  }

  async function acceptMeteredPause() {
    meteredOffer = false;
    try {
      daemonSettings = await api.updateSettings({ pauseOnMetered: true });
      showNotice("Downloads pause on metered connections.");
    } catch {
      showNotice("The setting could not be saved.");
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
      const filtered = page.items.filter(matchesClientFilters);
      const sorted = sortLoadedRows(filtered, sort);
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
      cache.appendPage(page.items.filter(matchesClientFilters), page.nextCursor);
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

  async function handleAddUrl(args: AddUrlArgs) {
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
      await api.deleteDownload(id, true).catch(() => {});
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

  async function loadFolder(id: string) {
    try {
      const { summary } = await api.getDownloadDetail(id);
      const existing = cache.rows.get(id);
      if (!existing) return;
      existing.destDir = summary.destDir;
      rowMap.set(id, { ...existing });
    } catch {
      // The next resync brings the folder.
    }
  }

  let postprocTimer: ReturnType<typeof setTimeout> | undefined;

  async function loadInspectedDetail(id: string) {
    try {
      const detail = await api.getDownloadDetail(id);
      if (inspectedId !== id) return;
      inspectedDetail = detail;
      // No event tells when the checks and actions after a download are over.
      if (detail.postprocStatus === "running") {
        clearTimeout(postprocTimer);
        postprocTimer = setTimeout(() => {
          if (inspectedId === id) void loadInspectedDetail(id);
        }, 2000);
      }
    } catch {
      // Keep summary data visible if detail call fails temporarily.
    }
  }

  function setInspected(id: string | null) {
    inspectedId = id;
    inspectedSegments = null;
    inspectedDetail = null;
    void api.setInspectedDownload(id).catch(() => {});
    if (id) void loadInspectedDetail(id);
  }

  function handleInspect(row: DownloadRow) {
    const idx = cache.indexOf(row.id);
    if (idx >= 0) {
      focusedIndex = idx;
      selection = selectSingle(row.id, idx);
    }
    drawerOpen = true;
    persistPrefs({ drawerOpen: true });
    setInspected(row.id);
    announce(`Inspecting ${row.filename} (${row.state})`);
  }

  function toggleInspector() {
    if (drawerOpen) {
      drawerOpen = false;
      persistPrefs({ drawerOpen: false });
      setInspected(null);
    } else {
      const id = rowOrder[focusedIndex] ?? Array.from(selection.ids)[0] ?? null;
      if (!id) return;
      drawerOpen = true;
      persistPrefs({ drawerOpen: true });
      setInspected(id);
    }
  }

  function recordRecentCommand(id: string) {
    const next = [id, ...recentCommandIds.filter((c) => c !== id)].slice(0, 10);
    recentCommandIds = next;
    persistPrefs({ recentCommands: next });
  }

  async function openSettings(tab: SettingsTab = "general") {
    settingsTab = tab;
    settingsOpen = true;
    try {
      const [s, r, sc] = await Promise.all([
        api.getSettings(),
        api.listRules(),
        api.getSchedule(),
      ]);
      daemonSettings = s;
      routingRules = r;
      scheduleConfig = sc;
    } catch {
      // Keep current cached state if daemon is temporarily unreachable.
    }
  }

  function throttleBadgeLabel(reason: StatsView["throttleReason"]): string | null {
    switch (reason) {
      case "manual":
        return "Manual";
      case "schedule":
        return "Schedule";
      case "rtt_bufferbloat":
        return "RTT";
      default:
        return null;
    }
  }

  async function toggleBasket() {
    try {
      dropBasketEnabled = await api.toggleDropBasket();
    } catch {
      showNotice("Could not toggle drop basket.");
    }
  }

  async function copyText(text: string, label: string) {
    try {
      await navigator.clipboard.writeText(text);
      showNotice(`Copied ${label}`);
    } catch {
      showNotice("Clipboard unavailable.");
    }
  }

  let paletteCommands = $derived<PaletteCommand[]>([
    {
      id: "add-url",
      label: "Add URL…",
      group: "Downloads",
      shortcut: "Ctrl+N",
      run: () => {
        addInitialUrl = "";
        addOpen = true;
      },
    },
    { id: "pause-all", label: "Pause all", group: "Queue", shortcut: "Ctrl+Shift+P", run: pauseAll },
    { id: "resume-all", label: "Resume all", group: "Queue", shortcut: "Ctrl+Shift+R", run: resumeAll },
    {
      id: "limit-unlimited",
      label: "Speed limit: Unlimited",
      group: "Speed",
      run: async () => {
        await api.updateSettings({ globalMaxBps: null }).catch(() => {});
        showNotice("Speed limit removed.");
      },
    },
    {
      id: "limit-50mb",
      label: "Speed limit: 50 MB/s",
      group: "Speed",
      run: async () => {
        await api.updateSettings({ globalMaxBps: 50_000_000 }).catch(() => {});
        showNotice("Speed limit set to 50 MB/s.");
      },
    },
    {
      id: "limit-10mb",
      label: "Speed limit: 10 MB/s",
      group: "Speed",
      run: async () => {
        await api.updateSettings({ globalMaxBps: 10_000_000 }).catch(() => {});
        showNotice("Speed limit set to 10 MB/s.");
      },
    },
    {
      id: "limit-2mb",
      label: "Speed limit: 2 MB/s",
      group: "Speed",
      run: async () => {
        await api.updateSettings({ globalMaxBps: 2_000_000 }).catch(() => {});
        showNotice("Speed limit set to 2 MB/s.");
      },
    },
    {
      id: "toggle-silent",
      label: silentMode ? "Disable Silent Mode" : "Enable Silent Mode",
      group: "Notifications",
      run: () => {
        silentMode = !silentMode;
        persistPrefs({ silentMode });
      },
    },
    {
      id: "toggle-basket",
      label: dropBasketEnabled ? "Hide Drop Basket" : "Show Drop Basket",
      group: "Window",
      run: toggleBasket,
    },
    {
      id: "toggle-inspector",
      label: drawerOpen ? "Close Inspector" : "Open Inspector",
      group: "View",
      shortcut: "Ctrl+I",
      run: toggleInspector,
    },
    { id: "cycle-theme", label: `Cycle theme (${theme})`, group: "View", run: cycleTheme },
    { id: "toggle-density", label: `Toggle density (${density})`, group: "View", run: toggleDensity },
    { id: "toggle-sidebar", label: "Toggle sidebar", group: "View", shortcut: "Ctrl+B", run: toggleSidebar },
    {
      id: "open-settings",
      label: "Open Settings",
      group: "Config",
      shortcut: "Ctrl+,",
      run: () => void openSettings("general"),
    },
    {
      id: "open-rules",
      label: "Open Routing Rules",
      group: "Config",
      run: () => void openSettings("rules"),
    },
    {
      id: "open-scheduler",
      label: "Open Scheduler & Throttling",
      group: "Config",
      run: () => void openSettings("schedule"),
    },
  ]);

  /** The event does not say whether the user or the metered connection paused the download. */
  async function loadPauseReason(id: string) {
    try {
      const { summary } = await api.getDownloadDetail(id);
      const existing = cache.rows.get(id);
      if (!existing || existing.state !== "Paused" || summary.pauseReason !== "metered") return;
      existing.pauseReason = "metered";
      rowMap.set(id, { ...existing });
      announce(`${existing.filename} paused: metered connection`);
    } catch {
      // The row says "Paused", which is true as well.
    }
  }

  function handleDiscreteEvent(evt: DiscreteEventView) {
    if (evt.type === "state_changed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = evt.to;
        existing.pauseReason = null;
        rowMap.set(evt.id, { ...existing });
        if (evt.to === "Paused") void loadPauseReason(evt.id);
      }
      pushLog(evt.id, `${evt.from} → ${evt.to}`);
      if (inspectedId === evt.id) void loadInspectedDetail(evt.id);
      void loadStats();
    } else if (evt.type === "completed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = "Completed";
        existing.downloadedBytes = evt.totalBytes;
        existing.totalBytes = evt.totalBytes;
        rowMap.set(evt.id, { ...existing });
        announce(`${existing.filename} completed`);
        pushToast(`Completed: ${existing.filename}`, "ok");
      }
      pushLog(evt.id, `Completed (${evt.totalBytes} bytes)`);
      if (inspectedId === evt.id) void loadInspectedDetail(evt.id);
      void loadStats();
    } else if (evt.type === "download_failed") {
      const existing = cache.rows.get(evt.id);
      if (existing) {
        existing.state = "Failed";
        existing.errorCode = evt.code;
        rowMap.set(evt.id, { ...existing });
        announce(`${existing.filename} failed`);
        pushToast(`Failed: ${existing.filename}`, "err");
      }
      pushLog(evt.id, `Failed (${evt.code}): ${evt.message}`);
      if (inspectedId === evt.id) void loadInspectedDetail(evt.id);
      void loadStats();
    } else if (evt.type === "smart_refresh_required") {
      const existing = cache.rows.get(evt.downloadId);
      if (existing) {
        existing.state = "AwaitingRefresh";
        rowMap.set(evt.downloadId, { ...existing });
      }
      pushLog(evt.downloadId, "Smart Refresh required (link expired)");
      announce(`${evt.filename} needs refresh`);
      pushToast(`Refresh needed: ${evt.filename}`, "info");
      if (inspectedId === evt.downloadId) void loadInspectedDetail(evt.downloadId);
      void loadStats();
    } else if (evt.type === "rule_applied") {
      pushLog(evt.id, `Routed to ${evt.category}${evt.ruleName ? ` (${evt.ruleName})` : ""}`);
      if (evt.ruleId === null) {
        const text = "Not enough space in the usual folder. Saving to the overflow folder.";
        announce(text);
        pushToast(text, "info");
      }
      // Events carry no path, so the new folder is read from the download.
      void loadFolder(evt.id);
    }
  }

  function handleGlobalKeydown(e: KeyboardEvent) {
    const mod = e.ctrlKey || e.metaKey;
    const tag = (e.target as HTMLElement | null)?.tagName ?? "";
    const inInput = tag === "INPUT" || tag === "TEXTAREA";

    if (e.key === "Escape" && toasts.length > 0) {
      dismissAllToasts();
    }
    if (mod && e.key === ",") {
      e.preventDefault();
      void openSettings("general");
    } else if (mod && e.key.toLowerCase() === "k") {
      e.preventDefault();
      paletteOpen = !paletteOpen;
    } else if (mod && e.key.toLowerCase() === "i") {
      e.preventDefault();
      toggleInspector();
    } else if (mod && e.key.toLowerCase() === "b") {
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
      drawerOpen = prefs.drawerOpen ?? false;
      drawerHeight = prefs.drawerHeight ?? 280;
      drawerDock = prefs.drawerDock === "right" ? "right" : "bottom";
      dropBasketEnabled = prefs.dropBasketEnabled ?? false;
      recentCommandIds = prefs.recentCommands ?? [];
      if (prefs.columns.length > 0) columns = prefs.columns;
      sort = prefs.sort;
      silentMode = prefs.silentMode;
      clipboardMonitor = Boolean(prefs.clipboardMonitor);
      mediaPlayerPath = prefs.mediaPlayerPath ?? null;
      meteredOfferSeen = prefs.meteredOfferSeen ?? false;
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
      api.onPowerCountdown((payload) => {
        powerCountdown = payload;
        sessionPowerAction = "none";
      }),
      api.onClipboardUrl((payload) => {
        clipboardPromptUrl = payload.url;
      }),
      api.onProgress((payload) => {
        coalescer.push(payload);
        scheduleProgressFlush();
      }),
      api.onSegments((segPayload) => {
        if (inspectedId === segPayload.id) inspectedSegments = segPayload;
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
        } else {
          void loadInitialList();
        }
      }),
    ]).catch(() => [] as (() => void)[]);

    unlisteners = subs;
    // No event reports a change of the connection cost; the daemon looks every 15 s as well.
    meteredTimer = setInterval(() => {
      if (connection.state === "connected" && document.visibilityState === "visible") {
        void loadStats();
      }
    }, 15_000);
  });

  onDestroy(() => {
    if (rafId !== null) cancelAnimationFrame(rafId);
    if (searchTimer) clearTimeout(searchTimer);
    if (meteredTimer) clearInterval(meteredTimer);
    if (undoToast) clearTimeout(undoToast.timer);
    dismissAllToasts();
    for (const unlisten of unlisteners) unlisten();
  });
</script>

<svelte:window
  onkeydown={handleGlobalKeydown}
  onresize={() => (viewportWidth = window.innerWidth)}
/>

<div class="shell" data-silent={silentMode}>
  <nav
    class="sidebar"
    class:collapsed={sidebarCollapsed}
    aria-label="Queue filters and categories"
  >
    <div class="sidebar-top">
      {#if !sidebarCollapsed}
        <span class="brand"><BrandMark wordmark size={22} /></span>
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
          <Icon name={f.icon} size={16} />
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
          <Icon name="plus" size={16} />
          <span>Add URL</span>
        </button>
        <button type="button" class="btn secondary" onclick={resumeSelected}>
          <Icon name="play" size={16} />
          <span>Resume</span>
        </button>
        <button type="button" class="btn secondary" onclick={pauseSelected}>
          <Icon name="pause" size={16} />
          <span>Pause</span>
        </button>
        <button type="button" class="btn secondary" onclick={pauseAll}>
          <Icon name="pause-circle" size={16} />
          <span>Pause all</span>
        </button>
      </div>

      <div class="toolbar-right">
        <div class="search-wrap">
          <Icon name="search" size={16} />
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
          aria-label="Command palette (Ctrl+K)"
          title="Command palette (Ctrl+K)"
          onclick={() => (paletteOpen = true)}
        >
          <Icon name="command" size={16} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label={dropBasketEnabled ? "Hide drop basket" : "Show drop basket"}
          title="Toggle floating drop basket"
          onclick={() => void toggleBasket()}
        >
          <Icon name="pin" size={16} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label={density === "compact" ? "Switch to default row density" : "Switch to compact row density"}
          title={`Row density: ${density}`}
          onclick={toggleDensity}
        >
          <Icon name="layers" size={16} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label="Settings (Ctrl+,)"
          title="Settings (Ctrl+,)"
          onclick={() => void openSettings("general")}
        >
          <Icon name="settings" size={16} />
        </button>
        <button
          type="button"
          class="icon-btn"
          aria-label={`Theme: ${theme}. Click to cycle.`}
          title={`Theme: ${theme}`}
          onclick={cycleTheme}
        >
          <Icon name={theme === "dark" ? "moon" : "sun"} size={16} />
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

    <main class="main" class:dock-right={drawerOpen && inspectedRow && effectiveDock === "right"}>
      <DownloadTable
        {rowOrder}
        {rowMap}
        totalCount={effectiveTotal}
        {rowHeight}
        bottomPaddingPx={drawerBottomPadding}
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
        onVisibleRangeChange={handleVisibleRangeChange}
        onTogglePause={(row) => void togglePause(row)}
        onDelete={requestDelete}
        onCancel={(row) => void cancelOne(row)}
        onCopyUrls={(rows) => void copyUrls(rows)}
        onInspect={handleInspect}
      />

      <InspectorDrawer
        open={drawerOpen}
        dock={effectiveDock}
        heightPx={drawerHeight}
        row={inspectedRow}
        detail={inspectedDetail}
        liveSegments={inspectedSegments}
        logs={inspectedLogs}
        loadPeers={(id) => api.getDownloadPeers(id)}
        loadDiagnostics={api.getDownloadDiagnostics}
        onOpenSettings={(tab) => void openSettings(tab)}
        onClose={() => {
          drawerOpen = false;
          persistPrefs({ drawerOpen: false });
          setInspected(null);
        }}
        onHeightChange={(px) => {
          drawerHeight = px;
          persistPrefs({ drawerHeight: px });
        }}
        onDockToggle={() => {
          drawerDock = drawerDock === "bottom" ? "right" : "bottom";
          persistPrefs({ drawerDock });
        }}
        onPause={(row) => void togglePause(row)}
        onResume={(row) => void togglePause(row)}
        onRestartFromZero={(row) => {
          void api.resumeDownload(row.id, true).then(() => Promise.all([loadStats(), loadInitialList()]));
        }}
        onCancel={(row) => void cancelOne(row)}
        onOpenFile={(id) =>
          void api
            .openFile(id)
            .catch((e) =>
              showNotice((e as { message?: string } | null)?.message ?? "Could not open file."),
            )}
        onRevealInFolder={(id) => void api.revealInFolder(id).catch(() => showNotice("Could not reveal file."))}
        onVerify={async (id, algo, expectedHex, checkSignature) => {
          try {
            const result = await api.verifyDownload({
              id,
              ...(algo ? { algo } : {}),
              ...(expectedHex ? { expectedHex } : {}),
              ...(checkSignature ? { checkSignature } : {}),
            });
            if (checkSignature) void loadInspectedDetail(id);
            return result;
          } catch {
            showNotice("Checksum verification failed.");
            return null;
          }
        }}
        onOpenRefresh={(row) => (refreshTarget = row)}
        onOpenRelink={(row) => (relinkTarget = row)}
        onOpenHandoff={(row) => (handoffTarget = row)}
        onExportReceipt={(id) => {
          void api
            .exportReceipt(id)
            .then((written) => {
              if (written) showNotice("Receipt written.");
            })
            .catch((e) =>
              showNotice((e as { message?: string } | null)?.message ?? "Could not export the receipt."),
            );
        }}
        onDelete={requestDelete}
        onCopy={(text, label) => void copyText(text, label)}
        onExtract={(id) => {
          void api
            .extractDownload({ id })
            .then((r) => showNotice(`Extracted ${r.files_extracted} file(s).`))
            .catch((e) => showNotice((e as { message?: string } | null)?.message ?? "Extraction failed."));
        }}
        onPreviewMedia={(id) => {
          void api
            .previewMedia(id)
            .catch((e) => showNotice((e as { message?: string } | null)?.message ?? "Preview failed."));
        }}
      />

      {#if toasts.length > 0 && !silentMode}
        <div class="toast-stack" aria-live="polite">
          {#each toasts as t (t.id)}
            <div class={`toast-item tone-${t.tone}`} role="status">
              <span>{t.message}</span>
            </div>
          {/each}
        </div>
      {/if}

      {#if undoToast}
        <div class="toast" role="status">
          <span>{undoToast.message}</span>
          <button type="button" class="btn secondary small" onclick={undoDelete}>Undo</button>
        </div>
      {/if}

      {#if meteredOffer && !undoToast && !clipboardPromptUrl}
        <div class="toast" role="status">
          <span>This connection is metered. Pause downloads on metered connections?</span>
          <button type="button" class="btn primary small" onclick={() => void acceptMeteredPause()}>
            Pause on metered
          </button>
          <button type="button" class="btn secondary small" onclick={() => (meteredOffer = false)}>
            No, thanks
          </button>
        </div>
      {/if}

      {#if clipboardPromptUrl}
        <div class="toast" role="status">
          <span>Download copied URL? {clipboardPromptUrl.slice(0, 64)}</span>
          <button
            type="button"
            class="btn primary small"
            onclick={() => {
              addInitialUrl = clipboardPromptUrl ?? "";
              clipboardPromptUrl = null;
              addOpen = true;
            }}
          >
            Add
          </button>
          <button
            type="button"
            class="btn secondary small"
            onclick={() => (clipboardPromptUrl = null)}
          >
            Dismiss
          </button>
        </div>
      {/if}
    </main>

    <footer class="status-bar">
      <span class="num">↓ {formatSpeed(stats.globalBps)}</span>
      {#if throttleBadgeLabel(stats.throttleReason) && stats.effectiveMaxBps !== null && stats.effectiveMaxBps !== undefined}
        <span class="throttle-pill" title="Active bandwidth limit reason">
          Cap {formatSpeed(stats.effectiveMaxBps)} ({throttleBadgeLabel(stats.throttleReason)})
        </span>
      {/if}
      <span aria-hidden="true">·</span>
      <span class="num">{stats.active} active</span>
      <span aria-hidden="true">·</span>
      <span class="num">{stats.queued} queued</span>
      <span role="status">
        {#if stats.meteredStatus === "metered"}
          <span class="throttle-pill" title="The current connection is metered">Metered</span>
        {/if}
      </span>
      {#if isPortable}
        <span aria-hidden="true">·</span>
        <span>Portable</span>
      {/if}
      <span aria-hidden="true">·</span>
      <label class="power-select">
        <span>After queue:</span>
        <select
          aria-label="Session post-queue power action"
          value={sessionPowerAction}
          onchange={(e) => {
            const next = (e.currentTarget as HTMLSelectElement).value as SessionPowerAction;
            sessionPowerAction = next;
            void api.setPowerAction(next).catch(() => {});
          }}
        >
          <option value="none">Do nothing</option>
          <option value="sleep">Sleep</option>
          <option value="shutdown">Shutdown</option>
        </select>
      </label>
    </footer>
  </div>
</div>

<div class="sr-only" aria-live="polite">{liveAnnouncement}</div>

<PowerCountdownModal
  payload={powerCountdown}
  onCancel={() => {
    powerCountdown = null;
    sessionPowerAction = "none";
    void api.setPowerAction("none").catch(() => {});
    showNotice("Scheduled power action cancelled.");
  }}
  onExecute={(action) => {
    powerCountdown = null;
    void api
      .triggerPowerActionNow(action)
      .catch((e) => showNotice((e as { message?: string } | null)?.message ?? "Power action failed."));
  }}
/>

<AddUrlDialog
  open={addOpen}
  initialUrl={addInitialUrl}
  onClose={() => (addOpen = false)}
  onSubmit={handleAddUrl}
  onPickDirectory={async () => (await api.pickDirectory()).path}
  loadRecentFolders={api.getRecentFolders}
  onParseCurl={api.parseCurlCommand}
/>

<RefreshDialog
  open={refreshTarget !== null}
  row={refreshTarget}
  onClose={() => (refreshTarget = null)}
  onRefresh={async (id, newUrl, referrerUrl) => {
    const res = await api.refreshDownload(
      referrerUrl ? { id, newUrl, referrerUrl } : { id, newUrl },
    );
    await Promise.all([loadStats(), loadInitialList()]);
    if (inspectedId === id) void loadInspectedDetail(id);
    return res;
  }}
  onRestartFromZero={async (id) => {
    await api.resumeDownload(id, true);
    await Promise.all([loadStats(), loadInitialList()]);
  }}
/>

<HandoffDialog
  row={handoffTarget}
  headerNames={inspectedDetail?.summary.id === handoffTarget?.id
    ? (inspectedDetail?.requestHeaderNames ?? [])
    : []}
  onClose={() => (handoffTarget = null)}
  onDone={({ handoff, withheldHeaders }) => {
    const id = handoffTarget?.id;
    handoffTarget = null;
    showNotice(
      withheldHeaders.length === 0
        ? `Handed off to ${handoff.remoteLabel}.`
        : `Handed off to ${handoff.remoteLabel}. Not sent: ${withheldHeaders.join(", ")}. The site may need them.`,
    );
    void Promise.all([loadStats(), loadInitialList()]);
    if (id && inspectedId === id) void loadInspectedDetail(id);
  }}
  onManageRemotes={() => {
    handoffTarget = null;
    void openSettings("remotes");
  }}
/>

<RelinkDialog
  open={relinkTarget !== null}
  row={relinkTarget}
  onClose={() => (relinkTarget = null)}
  onPickFile={async () => (await api.pickFile()).path}
  onRelink={async (id, newPath, verifyBlake3) => {
    const res = await api.relinkDownload({ id, newPath, verifyBlake3 });
    await Promise.all([loadStats(), loadInitialList()]);
    if (inspectedId === id) void loadInspectedDetail(id);
    return res;
  }}
/>

<CommandPalette
  open={paletteOpen}
  commands={paletteCommands}
  {recentCommandIds}
  onClose={() => (paletteOpen = false)}
  onExecuteCommand={recordRecentCommand}
  onQuickAdd={async (url, startPaused) => {
    await handleAddUrl({ url, startPaused });
  }}
  onSearchHistory={async (query) => api.searchHistory({ query, limit: 25, offset: 0 })}
  onSelectRow={handleInspect}
/>

<SettingsModal
  open={settingsOpen}
  initialTab={settingsTab}
  settings={daemonSettings}
  {silentMode}
  {portable}
  rules={routingRules}
  schedule={scheduleConfig}
  onClose={() => (settingsOpen = false)}
  onSaveSettings={async (patch) => {
    daemonSettings = await api.updateSettings(patch);
    await loadStats();
  }}
  onToggleSilentMode={(val) => {
    silentMode = val;
    persistPrefs({ silentMode: val });
  }}
  onPickDirectory={async () => (await api.pickDirectory()).path}
  onCreateRule={async (rule) => {
    await api.createRule(rule);
    routingRules = await api.listRules();
  }}
  onUpdateRule={async (id, rule) => {
    await api.updateRule(id, rule);
    routingRules = await api.listRules();
  }}
  onDeleteRule={async (id) => {
    await api.deleteRule(id);
    routingRules = await api.listRules();
  }}
  onTestRule={async (args) => api.testRoutingRule(args)}
  onSaveSchedule={async (next) => {
    scheduleConfig = await api.updateSchedule(next);
    await loadStats();
  }}
  onCheckUpdates={async () => api.checkForUpdates()}
  onDownloadUpdate={async () => {
    await api.downloadUpdate();
    showNotice("Downloading verified update via daemon…");
  }}
  {mediaPlayerPath}
  {clipboardMonitor}
  onUpdatePrefs={async (patch) => {
    if (patch.mediaPlayerPath !== undefined) {
      mediaPlayerPath = patch.mediaPlayerPath;
      persistPrefs({ mediaPlayerPath: patch.mediaPlayerPath });
    }
    if (patch.clipboardMonitor !== undefined) {
      clipboardMonitor = await api.setClipboardMonitor(patch.clipboardMonitor);
    }
  }}
  onOpenUpdate={async () => {
    await api.openDownloadedUpdate();
  }}
  onNativeHostStatus={(browsers) => api.nativeHostStatus(browsers)}
  onNativeHostInstallPlan={(browsers) => api.nativeHostInstallPlan(browsers)}
  onNativeHostInstall={async (args) => {
    const plan = await api.nativeHostInstall(args);
    showNotice("Browser integration registered.");
    return plan;
  }}
  onNativeHostUninstall={async (args) => {
    const plan = await api.nativeHostUninstall(args);
    showNotice("Browser integration removed.");
    return plan;
  }}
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
    padding-left: var(--sp-1);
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
    color: var(--on-danger);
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
  .main.dock-right {
    flex-direction: row;
  }
  .toast-stack {
    position: absolute;
    top: var(--sp-2);
    right: var(--sp-3);
    z-index: 35;
    display: flex;
    flex-direction: column;
    gap: 6px;
    pointer-events: none;
  }
  .toast-item {
    padding: 6px var(--sp-3);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    box-shadow: var(--shadow-popover);
    font-size: var(--fs-xs);
    max-width: 320px;
  }
  .toast-item.tone-ok {
    border-left: 3px solid var(--status-success);
  }
  .toast-item.tone-err {
    border-left: 3px solid var(--status-danger);
  }
  .toast-item.tone-info {
    border-left: 3px solid var(--status-info);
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
  .throttle-pill {
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    color: var(--status-info);
    font-variant-numeric: tabular-nums;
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
