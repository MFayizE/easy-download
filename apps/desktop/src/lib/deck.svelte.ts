import { SvelteMap } from "svelte/reactivity";
import { messageOf } from "./errors";
import { isArchive } from "./fileKind";
import { addedAfter, filterOf, type AddedSince } from "./filters";
import { clockTime, shortReason } from "./format";
import { api } from "./ipc";
import type { Notices, ToastAction } from "./notices.svelte";
import type { Preferences } from "./preferences.svelte";
import { canExtract } from "./rowState";
import type {
  AddUrlArgs,
  AddUrlResult,
  ConnectionState,
  DiscreteEventView,
  DownloadRow,
  DownloadState,
  LinePlace,
  ProgressPayload,
  QueueDto,
  QueueFilter,
  ResyncPayload,
  SortPref,
  StatsView,
} from "./types";
import {
  createSelection,
  FrameProgressCoalescer,
  PAGE_SIZE,
  sortLoadedRows,
  WindowedRowCache,
  type SelectionState,
} from "./windowCache";

const SEARCH_LIMIT = 200;
const SEARCH_DELAY_MS = 120;
const UNDO_MS = 8000;
const LOG_LINES = 40;

interface BenchWindow {
  __downdeckBenchFlushSamples?: number[];
  __downdeckBenchRunFlush50?: () => number;
}

/** The list of downloads: its loaded window, filters, selection, live progress and actions. */
export class Deck {
  readonly cache = new WindowedRowCache();
  readonly rowMap = new SvelteMap<string, DownloadRow>();
  readonly logs = new SvelteMap<string, string[]>();
  /** What is done with a file now, such as "Extracting". */
  readonly doing = new SvelteMap<string, string>();
  readonly #coalescer = new FrameProgressCoalescer();

  connection = $state<ConnectionState>({ state: "starting" });
  stats = $state<StatsView>({
    countsByState: {},
    countsByCategory: {},
    globalBps: 0,
    active: 0,
    queued: 0,
  });
  rowOrder = $state.raw<string[]>([]);
  /** The first answer of the daemon has arrived. */
  loaded = $state(false);
  filter = $state<QueueFilter>("All");
  /** "Queued" shows the line as it is, until the user sorts by a column. */
  #byPlace = $state(false);
  categories = $state.raw<readonly string[]>([]);
  addedSince = $state<AddedSince>("any");
  /** 0: downloads of any size, also of an unknown one. */
  minBytes = $state(0);
  /** What stands in the search field. */
  query = $state("");
  /** What the list shows; follows `query` after a short pause. */
  search = $state("");
  selection = $state<SelectionState>(createSelection());
  focusedIndex = $state(0);
  /** Removed from the list; the daemon hears of it when the time for "Undo" is over. */
  undo = $state<{ message: string; ids: string[] } | null>(null);
  meteredOffer = $state(false);
  /** The named queues, beside the main one. */
  queues = $state.raw<QueueDto[]>([]);
  /** The settings extract every archive. */
  autoExtract = $state(false);
  #searchTotal = $state(0);
  /** The daemon has more rows for this view. */
  #hasMore = $state(false);

  /** Never drops these rows from memory. */
  pinnedId: string | null = null;
  /** Something happened to this download. */
  onChanged: (id: string) => void = () => {};
  /** Asks how to extract this archive. */
  onExtract: (row: DownloadRow) => void = () => {};

  readonly searching = $derived(this.search.trim() !== "");
  /** Something other than the state decides what the list shows, so no counter knows how much it is. */
  readonly #narrowed = $derived(
    this.categories.length > 0 || this.addedSince !== "any" || this.minBytes > 0,
  );
  readonly total = $derived.by(() => {
    if (this.#narrowed) return this.rowOrder.length + (this.#hasMore ? 1 : 0);
    return this.searching ? this.#searchTotal : this.count(this.filter);
  });
  /** The number beside the title of the list. */
  readonly shownCount = $derived(
    this.#narrowed && this.#hasMore
      ? `${this.rowOrder.length.toLocaleString()}+`
      : this.total.toLocaleString(),
  );
  /** Nothing was ever downloaded, so there is nothing to filter or search either. */
  readonly isEmpty = $derived(this.loaded && this.count("All") === 0 && this.rowOrder.length === 0);

  readonly #prefs: Preferences;
  readonly #notices: Notices;
  #frame: number | null = null;
  #searchTimer: ReturnType<typeof setTimeout> | undefined;
  #undoTimer: ReturnType<typeof setTimeout> | undefined;
  #loadingMore = false;
  #refetching = false;
  /** The newest request for the list. The answer to an older one is dropped. */
  #request = 0;
  /** The view was changed since the last answer, so the cursor stands where that put it. */
  #viewChanged = false;
  #showingNew = false;
  #moreNew = false;
  /** Taken out of the list here. The daemon may not know it yet. */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup, never read reactively
  readonly #removed = new Set<string>();
  /** Work that the user asked for here. The answer is shown in silent mode too. */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup, never read reactively
  readonly #asked = new Set<string>();

  constructor(prefs: Preferences, notices: Notices) {
    this.#prefs = prefs;
    this.#notices = notices;
  }

  get sort(): SortPref {
    const byPlace = this.#byPlace && !this.searching;
    return byPlace ? { field: "linePlace", dir: "asc" } : this.#prefs.sort;
  }

  /** The whole line is on display, so that it can be put in another order. */
  get canArrange(): boolean {
    return this.#byPlace && !this.searching && !this.#narrowed && !this.#hasMore;
  }

  count(filter: QueueFilter): number {
    const by = this.stats.countsByState;
    const { states } = filterOf(filter);
    const counted = states.length > 0 ? states.map((s) => by[s] ?? 0) : Object.values(by);
    return counted.reduce((sum, n) => sum + n, 0);
  }

  // --- Loading -------------------------------------------------------------------------------

  /** Reads the counts and the list again. */
  async refresh(): Promise<void> {
    await Promise.all([this.loadStats(), this.load()]);
  }

  /** Reads the settings that the list needs. */
  async loadSettings(): Promise<void> {
    const [general, after] = await Promise.all([
      api.getSettings().catch(() => null),
      api.getPostprocSettings().catch(() => null),
    ]);
    this.queues = general?.queues ?? this.queues;
    this.autoExtract = after?.settings.auto_extract ?? this.autoExtract;
  }

  /** Reads the counts. `changed` is the download that an event was about, with its new state. */
  async loadStats(changed?: { id: string; state: DownloadState }): Promise<void> {
    const { filter } = this;
    const before = this.count(filter);
    try {
      this.stats = await api.getStats();
    } catch {
      // The banner about the connection says what is wrong.
      return;
    }
    // The count alone is not enough: one download can leave this view while another one enters it.
    const unknown = changed && this.#inFilter(changed.state) && !this.#knows(changed.id);
    const grown = filter === this.filter && this.count(filter) > before;
    if (this.loaded && !this.searching && (unknown || grown)) void this.#showNew();
    await this.#offerMeteredPause();
  }

  /**
   * This view has a download that is not in the list, for example one that came from the browser.
   * No event brings the row itself. Many of them at once cause few requests.
   */
  async #showNew(): Promise<void> {
    // Would throw a user who has scrolled through several pages back to the first one.
    if (this.cache.order.length > PAGE_SIZE) return;
    this.#moreNew = true;
    if (this.#showingNew) return;
    this.#showingNew = true;
    while (this.#moreNew) {
      this.#moreNew = false;
      await this.load(true);
    }
    this.#showingNew = false;
  }

  /** `sameView`: the cursor stays on its download, not on its line. */
  async load(sameView = false): Promise<void> {
    if (!sameView) this.#viewChanged = true;
    const request = ++this.#request;
    try {
      if (this.searching) {
        const found = await api.searchHistory({
          query: this.search,
          limit: SEARCH_LIMIT,
          offset: 0,
        });
        if (request !== this.#request) return;
        this.#searchTotal = found.totalEstimate;
        this.#show(found.items.filter(this.#matches), null);
      } else {
        const page = await api.listDownloads(this.#listArgs());
        if (request !== this.#request) return;
        this.#show(page.items.filter(this.#matches), page.nextCursor);
      }
      this.loaded = true;
    } catch {
      // What is shown stays when the daemon does not answer.
    }
  }

  async loadMore(): Promise<void> {
    const cursor = this.cache.nextCursor;
    if (this.#loadingMore || this.searching || !cursor) return;
    this.#loadingMore = true;
    const request = this.#request;
    try {
      const page = await api.listDownloads({ ...this.#listArgs(), cursor });
      // The list was read again in the meantime. This page does not follow the new one.
      if (request !== this.#request || cursor !== this.cache.nextCursor) return;
      this.cache.appendPage(page.items.filter(this.#matches), page.nextCursor);
      this.#sync();
    } catch {
      // Tried again when the user scrolls on.
    } finally {
      this.#loadingMore = false;
    }
  }

  resync(payload: ResyncPayload): void {
    this.#coalescer.clear();
    // The end of some of it may have been missed.
    this.doing.clear();
    this.stats = payload.stats;
    if (this.searching || this.filter !== "All" || this.#narrowed) {
      void this.load();
      return;
    }
    this.#request += 1;
    this.#show(payload.items, payload.nextCursor);
    this.loaded = true;
  }

  #listArgs() {
    const [category] = this.categories;
    const { states } = filterOf(this.filter);
    const createdAfterMs = addedAfter(this.addedSince);
    return {
      limit: PAGE_SIZE,
      ...(states.length > 0 && { states: [...states] }),
      // The daemon knows one type. `#matches` does the rest.
      ...(this.categories.length === 1 && category !== undefined && { category }),
      ...(this.minBytes > 0 && { minBytes: this.minBytes }),
      ...(createdAfterMs !== undefined && { createdAfterMs }),
    };
  }

  /** What no request asks for: several types at once, and every filter of a search. */
  readonly #matches = (row: DownloadRow): boolean =>
    !this.#removed.has(row.id) &&
    (this.categories.length === 0 || this.categories.includes(row.category)) &&
    (row.totalBytes ?? 0) >= this.minBytes &&
    row.createdAt >= (addedAfter(this.addedSince) ?? 0);

  #inFilter(state: DownloadState): boolean {
    const { states } = filterOf(this.filter);
    return states.length === 0 || states.includes(state);
  }

  #knows(id: string): boolean {
    return this.cache.indexOf(id) >= 0 || this.#removed.has(id);
  }

  #show(items: DownloadRow[], cursor: string | null): void {
    const focused = this.rowOrder[this.focusedIndex];
    const anchor = this.rowOrder[this.selection.anchorIndex ?? -1];
    const present = items.filter((row) => !this.#removed.has(row.id));
    this.cache.reset(sortLoadedRows(present, this.sort), cursor);
    // The page that is on its way belongs to the list before.
    this.#loadingMore = false;
    this.#sync();
    if (!this.#viewChanged) {
      const focusedNow = focused ? this.cache.indexOf(focused) : -1;
      const anchorNow = anchor ? this.cache.indexOf(anchor) : -1;
      if (focusedNow >= 0) this.focusedIndex = focusedNow;
      if (anchorNow >= 0) this.selection = { ...this.selection, anchorIndex: anchorNow };
    }
    this.#viewChanged = false;
  }

  /** Copies the cache to the view. Rows that did not change keep their object. */
  #sync(): void {
    this.rowOrder = [...this.cache.order];
    this.#hasMore = this.cache.nextCursor !== null;
    this.#dropEvicted();
    for (const [id, row] of this.cache.rows) {
      if (this.rowMap.get(id) !== row) this.rowMap.set(id, row);
    }
  }

  #dropEvicted(): void {
    for (const id of [...this.rowMap.keys()]) {
      if (!this.cache.rows.has(id)) this.rowMap.delete(id);
    }
  }

  /** Forgets rows far outside the visible part, and loads them again when they are needed. */
  visibleRange(start: number, end: number, viewportRows: number): void {
    const pinned = [...this.selection.ids];
    for (const id of [this.rowOrder[this.focusedIndex], this.pinnedId]) if (id) pinned.push(id);
    if (this.cache.evictOutside(start, end, viewportRows, pinned) > 0) this.#dropEvicted();

    if (this.#refetching || this.searching) return;
    const missing = this.rowOrder.slice(start, end + 1).some((id) => !this.cache.rows.has(id));
    if (missing) {
      this.#refetching = true;
      void this.load(true).finally(() => (this.#refetching = false));
    }
  }

  // --- Filters, search, order and selection ----------------------------------------------------

  setFilter(filter: QueueFilter): void {
    this.filter = filter;
    this.#byPlace = filter === "Queued";
    this.query = this.search = "";
    this.selection = createSelection();
    this.focusedIndex = 0;
    void this.load();
  }

  /** Shows one category, or adds it to the shown ones. A second click takes it back. */
  toggleCategory(category: string, several: boolean): void {
    const chosen = this.categories;
    const others = several ? chosen.filter((c) => c !== category) : [];
    const alreadyOn = chosen.includes(category) && (several || chosen.length === 1);
    this.categories = alreadyOn ? others : [...others, category];
    void this.load();
  }

  /** Shows only downloads that are new enough or large enough. */
  narrow(to: { addedSince?: AddedSince; minBytes?: number }): void {
    Object.assign(this, to);
    this.clearSelection();
    void this.load();
  }

  clearSelection(): void {
    this.selection = createSelection();
  }

  setQuery(text: string): void {
    if (text === this.query) return;
    this.query = text;
    clearTimeout(this.#searchTimer);
    this.#searchTimer = setTimeout(() => {
      this.search = text;
      void this.load();
    }, SEARCH_DELAY_MS);
  }

  setSort(sort: SortPref): void {
    this.#byPlace = false;
    this.#prefs.update({ sort });
    const rows = this.cache.order.flatMap((id) => this.cache.rows.get(id) ?? []);
    if (this.cache.order.length <= PAGE_SIZE && rows.length === this.cache.order.length) {
      this.#viewChanged = true;
      this.#show(rows, this.cache.nextCursor);
    } else {
      void this.load();
    }
  }

  readonly selectedIds = $derived(
    this.selection.allMatching
      ? this.rowOrder.filter((id) => !this.selection.excludedIds.has(id))
      : [...this.selection.ids],
  );

  /** The selected downloads, or the one under the keyboard cursor. */
  targets(): string[] {
    if (this.selectedIds.length > 0) return this.selectedIds;
    const id = this.rowOrder[this.focusedIndex];
    return id ? [id] : [];
  }

  // --- Actions ---------------------------------------------------------------------------------

  async add(args: AddUrlArgs): Promise<void> {
    await this.added([await api.addUrl(args)]);
  }

  /** Shows new downloads, and says which ones were in the history before. */
  async added(results: readonly AddUrlResult[]): Promise<void> {
    const known = results.filter((r) => r.duplicateOf).length;
    const what = results.length === 1 ? "Download added" : `${results.length} downloads added`;
    if (known > 0) {
      const which = results.length === 1 ? "It was" : `${known} of them were`;
      this.#notices.show(`${what}. ${which} already in the history.`);
    } else {
      this.#notices.announce(what);
    }
    await this.refresh();
  }

  async togglePause(row: DownloadRow): Promise<void> {
    try {
      if (["Paused", "Failed", "AwaitingRefresh"].includes(row.state)) {
        await api.resumeDownload(row.id);
      } else if (row.state !== "Completed" && row.state !== "Cancelled") {
        await api.pauseDownload(row.id);
      }
      await this.loadStats();
    } catch {
      this.#notices.show("Action failed.", "err");
    }
  }

  async resume(ids: readonly string[]): Promise<void> {
    for (const id of ids) await api.resumeDownload(id).catch(() => {});
    await this.loadStats();
  }

  /** Loads complete or cancelled downloads once more. Complete files stay. */
  async again(ids: readonly string[]): Promise<void> {
    let failure: unknown;
    for (const id of ids) await api.resumeDownload(id, true).catch((err: unknown) => (failure = err));
    if (failure) this.#notices.show(messageOf(failure, "Could not download it again."), "err");
    await this.refresh();
  }

  async pause(ids: readonly string[]): Promise<void> {
    for (const id of ids) await api.pauseDownload(id).catch(() => {});
    await this.loadStats();
  }

  /** Moves downloads in the waiting line. They keep their order among each other. */
  async arrange(ids: readonly string[], place: LinePlace): Promise<void> {
    for (const id of place === "first" ? [...ids].reverse() : ids) {
      await api.changeDownload(id, { place }).catch(() => {});
    }
    await Promise.all([this.loadStats(), this.load(true)]);
  }

  async stopSharing(rows: readonly DownloadRow[]): Promise<void> {
    for (const { id } of rows) await api.changeDownload(id, { seedRatio: 0 }).catch(() => {});
    await this.load(true);
  }

  async cancel(ids: readonly string[]): Promise<void> {
    for (const id of ids) await api.cancelDownload(id, true).catch(() => {});
    await this.refresh();
  }

  /** The daemon extracts or converts these files now, or extracts them when they are complete. */
  workStarted(ids: readonly string[]): void {
    for (const id of ids) {
      this.#asked.add(id);
      if (this.cache.rows.get(id)?.state !== "Completed") this.#patch(id, { extract: true });
    }
  }

  /** Whether this archive is extracted when it is complete. */
  readonly willExtract = (row: DownloadRow): boolean =>
    row.state !== "Completed" && canExtract(row) && (row.extract ?? this.autoExtract);

  /** Ends the work on these files, or keeps them from being extracted later. */
  async stopWork(rows: readonly DownloadRow[]): Promise<void> {
    for (const { id, state } of rows) {
      try {
        await api.workOnMedia(id, { kind: "stop" });
        if (state !== "Completed") this.#patch(id, { extract: false });
      } catch {
        this.#notices.show("Action failed.", "err");
      }
    }
  }

  async restartFromZero(id: string): Promise<void> {
    await api.resumeDownload(id, true);
    await this.refresh();
  }

  async pauseAll(): Promise<void> {
    await this.#everything("Paused", "Pause all failed.", api.pauseAll);
  }

  async resumeAll(): Promise<void> {
    await this.#everything("Resumed", "Resume all failed.", api.resumeAll);
  }

  async #everything(
    done: string,
    failed: string,
    run: () => Promise<{ affected: number }>,
  ): Promise<void> {
    try {
      const { affected } = await run();
      this.#notices.announce(`${done} ${affected} downloads`);
      await this.refresh();
    } catch {
      this.#notices.show(failed, "err");
    }
  }

  /** Takes downloads out of the list at once. The daemon hears of it after 8 s without "Undo". */
  remove(ids: string[]): void {
    this.#commitRemoval();
    for (const id of ids) this.#removed.add(id);
    this.cache.remove(ids);
    this.#sync();
    this.selection = createSelection();
    const what = ids.length === 1 ? "1 item" : `${ids.length} items`;
    this.undo = { message: `Removed ${what} from list`, ids };
    this.#undoTimer = setTimeout(() => {
      this.#commitRemoval();
      void this.loadStats();
    }, UNDO_MS);
  }

  #commitRemoval(): void {
    clearTimeout(this.#undoTimer);
    for (const id of this.undo?.ids ?? []) {
      // Not removed: it comes back with the next reading of the list.
      void api.deleteDownload(id).catch(() => this.#removed.delete(id));
    }
    this.undo = null;
  }

  undoRemoval(): void {
    clearTimeout(this.#undoTimer);
    for (const id of this.undo?.ids ?? []) this.#removed.delete(id);
    this.undo = null;
    void this.load();
  }

  /**
   * Removes downloads, and their files go to the recycle bin or away for good. The caller has asked
   * the user. Returns those that no recycle bin can take: nothing has happened to them.
   */
  async deleteFiles(ids: readonly string[], forGood: boolean): Promise<string[]> {
    let kept = 0;
    const left: string[] = [];
    // The daemon stops a running download itself.
    for (const id of ids) {
      await (forGood ? api.deleteDownload(id, true) : api.trashDownload(id)).catch((err: unknown) => {
        if (!forGood && (err as { status?: number } | null)?.status === 422) left.push(id);
        else kept += 1;
      });
    }
    if (kept > 0) {
      const what = kept === 1 ? "1 file was" : `${kept} files were`;
      this.#notices.show(`${what} not deleted. Another program may be using it.`, "err");
    }
    this.selection = createSelection();
    await this.refresh();
    return left;
  }

  // --- Metered connections -----------------------------------------------------------------------

  /** The first metered connection during a download: suggests the setting, once and never again. */
  async #offerMeteredPause(): Promise<void> {
    const prefs = this.#prefs;
    if (prefs.meteredOfferSeen || this.stats.meteredStatus !== "metered") return;
    if (this.stats.active === 0 || document.visibilityState !== "visible") return;
    prefs.meteredOfferSeen = true;
    const alreadyOn = await api.getSettings().then(
      (s) => s.pauseOnMetered,
      () => true,
    );
    if (alreadyOn) {
      prefs.meteredOfferSeen = false;
      return;
    }
    // Remembered when it is shown, so that a restart does not repeat it either.
    prefs.update({ meteredOfferSeen: true });
    this.meteredOffer = true;
  }

  async acceptMeteredPause(): Promise<void> {
    this.meteredOffer = false;
    try {
      await api.updateSettings({ pauseOnMetered: true });
      this.#notices.show("Downloads pause on metered connections.", "ok");
    } catch {
      this.#notices.show("The setting could not be saved.", "err");
    }
  }

  // --- Live data -----------------------------------------------------------------------------------

  /** Collects progress and draws it once per frame. */
  progress(payload: ProgressPayload): void {
    this.#coalescer.push(payload);
    this.#frame ??= requestAnimationFrame(() => {
      this.#frame = null;
      this.#flush();
    });
  }

  #flush(): void {
    const measured = document.documentElement.dataset.benchUi === "1";
    const start = measured ? performance.now() : 0;
    const updates = this.#coalescer.drain();
    if (updates.length === 0) return;
    this.stats = { ...this.stats, globalBps: this.#coalescer.lastGlobalBps };
    // Only the rows that changed, never the whole map: this runs ten times per second.
    this.cache.applyProgress(updates).forEach(this.#redraw);
    if (measured) this.#benchmark(start);
  }

  /** Hooks of the interface benchmark; they exist only when it asks for them. */
  #benchmark(start: number): void {
    const bench = window as unknown as BenchWindow;
    bench.__downdeckBenchRunFlush50 ??= () => {
      const synthetic = this.cache.order.slice(0, 50).map((id, i) => ({
        id,
        downloadedBytes: 1024 * (i + 1),
        totalBytes: 1_048_576,
        speedBps: 2_000_000 + i * 1000,
        etaSecs: 5,
        activeWorkers: 4,
        protocol: "H2",
      }));
      const from = performance.now();
      this.cache.applyProgress(synthetic).forEach(this.#redraw);
      return performance.now() - from;
    };
    bench.__downdeckBenchFlushSamples?.push(performance.now() - start);
  }

  readonly #redraw = (id: string): void => {
    const row = this.cache.rows.get(id);
    if (row) this.rowMap.set(id, { ...row });
  };

  /** Changes a loaded row and returns its file name. */
  #patch(id: string, change: Partial<DownloadRow>): string | null {
    const row = this.cache.rows.get(id);
    if (!row) return null;
    Object.assign(row, change);
    this.#redraw(id);
    return row.filename;
  }

  #log(id: string, entry: string): void {
    const line = `${clockTime()} ${entry}`;
    this.logs.set(id, [...(this.logs.get(id) ?? []), line].slice(-LOG_LINES));
  }

  event(evt: DiscreteEventView): void {
    const notices = this.#notices;
    switch (evt.type) {
      case "state_changed":
        if (evt.from === evt.to) {
          // It goes on in another folder, or a torrent has news.
          void this.#readPlace(evt.id);
          this.onChanged(evt.id);
          break;
        }
        this.#patch(evt.id, {
          state: evt.to,
          pauseReason: null,
          errorCode: null,
          errorMessage: null,
        });
        if (evt.to === "Paused") void this.#readPauseReason(evt.id);
        if (evt.to === "Queued" || evt.to === "AwaitingRefresh") void this.#readWaitReason(evt.id);
        this.#log(evt.id, `${evt.from} → ${evt.to}`);
        this.#changed(evt.id, evt.to);
        // The others in the line have moved up.
        if (evt.from === "Queued" && this.stats.queued > 1) void this.#showNew();
        break;
      case "completed": {
        const { totalBytes } = evt;
        const change = {
          state: "Completed",
          filePresence: "Present",
          downloadedBytes: totalBytes,
          totalBytes,
        } as const;
        const name = this.#patch(evt.id, change);
        if (name) {
          notices.announce(`${name} completed`);
          notices.notify(`Completed: ${name}`, "ok", this.#offerExtraction(evt.id));
        }
        this.#log(evt.id, `Completed (${totalBytes} bytes)`);
        this.#changed(evt.id, "Completed");
        break;
      }
      case "download_failed": {
        const name = this.#patch(evt.id, {
          state: "Failed",
          errorCode: evt.code,
          errorMessage: evt.message,
        });
        if (name) {
          notices.announce(`${name} failed`);
          notices.notify(`Failed: ${name}. ${shortReason(evt.message)}`, "err");
        }
        this.#log(evt.id, `Failed (${evt.code}): ${evt.message}`);
        this.#changed(evt.id, "Failed");
        break;
      }
      case "smart_refresh_required":
        this.#patch(evt.downloadId, { state: "AwaitingRefresh" });
        this.#log(evt.downloadId, "A new link is needed");
        notices.announce(`${evt.filename} needs a new link`);
        notices.notify(`New link needed: ${evt.filename}`);
        this.#changed(evt.downloadId, "AwaitingRefresh");
        break;
      case "removed":
        this.#removed.add(evt.id);
        this.cache.remove([evt.id]);
        this.#sync();
        if (this.selection.ids.has(evt.id)) this.selection = createSelection();
        void this.loadStats();
        break;
      case "actions_changed":
        this.#worked(evt.id, evt.status, evt.message);
        break;
      case "rule_applied":
        this.#log(evt.id, `Routed to ${evt.category}${evt.ruleName ? ` (${evt.ruleName})` : ""}`);
        if (evt.ruleId === null) {
          const text = "Not enough space in the usual folder. Saving to the overflow folder.";
          notices.announce(text);
          notices.notify(text);
        }
        void this.#readPlace(evt.id);
        break;
    }
  }

  /** For a new archive that nothing extracts by itself. */
  #offerExtraction(id: string) {
    const row = this.cache.rows.get(id);
    if (!row || !isArchive(row.filename) || (row.extract ?? this.autoExtract)) return undefined;
    return { label: "Extract…", run: () => this.onExtract(row) };
  }

  /** The daemon says how the checks, an extraction or a conversion go. */
  #worked(id: string, status: string, message: string | null): void {
    this.onChanged(id);
    if (status === "running") {
      if (message) this.doing.set(id, message);
      return;
    }
    this.doing.delete(id);
    this.#patch(id, { extract: status === "needs_password" });
    const asked = this.#asked.delete(id);
    if (message) this.#log(id, message);
    if (!message || message === "Stopped") return;
    const row = this.cache.rows.get(id);
    const text = row ? `${row.filename}: ${message}` : message;
    const good = ["ok", "extracted", "converted"].includes(status);
    const tell = (action?: ToastAction) => {
      const tone = good ? "ok" : "err";
      if (asked) this.#notices.show(text, tone, action);
      else this.#notices.notify(text, tone, action);
    };
    this.#notices.announce(text);
    if (status === "needs_password") {
      tell(row && { label: "Enter password…", run: () => this.onExtract(row) });
    } else if (good) {
      tell({ label: "Show", run: () => void api.revealInFolder(id).catch(() => {}) });
    } else {
      tell();
    }
  }

  #changed(id: string, state: DownloadState): void {
    this.onChanged(id);
    void this.loadStats({ id, state });
  }

  /** The event does not say whether the user or the metered connection paused the download. */
  async #readPauseReason(id: string): Promise<void> {
    try {
      const { summary } = await api.getDownloadDetail(id);
      if (this.cache.rows.get(id)?.state !== "Paused" || summary.pauseReason !== "metered") return;
      const name = this.#patch(id, { pauseReason: "metered" });
      this.#notices.announce(`${name} paused: metered connection`);
    } catch {
      // The row says "Paused", which is true as well.
    }
  }

  /** A download that waits after a network failure is not one that waits for its turn. */
  async #readWaitReason(id: string): Promise<void> {
    try {
      const { summary } = await api.getDownloadDetail(id);
      if (this.cache.rows.get(id)?.state !== "Queued" || !summary.errorCode) return;
      this.#patch(id, { errorCode: summary.errorCode });
    } catch {
      // The row says "Queued", which is true as well.
    }
  }

  /** Events carry no path, so a new folder and name are read from the download. */
  async #readPlace(id: string): Promise<void> {
    try {
      const { summary } = await api.getDownloadDetail(id);
      const { destDir, filename, totalBytes, torrent } = summary;
      const before = this.cache.rows.get(id)?.destDir;
      if (before && before !== destDir) this.#log(id, "Moved to the chosen folder");
      this.#patch(id, { destDir, filename, totalBytes, torrent: torrent ?? null });
    } catch {
      // The next resync brings the folder.
    }
  }

  destroy(): void {
    if (this.#frame !== null) cancelAnimationFrame(this.#frame);
    clearTimeout(this.#searchTimer);
    clearTimeout(this.#undoTimer);
  }
}
