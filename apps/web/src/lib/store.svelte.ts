import { api, ApiError } from "./api";
import { EventsClient, type LinkStatus } from "./events";
import type { DownloadEvent, DownloadState, DownloadSummary, Row, Scope, StatsResponse } from "./types";

const PAGE = 500;
const MAX_ROWS = 5_000;

/** Sidebar state groups. */
export type StateFilter = "all" | "active" | "queued" | "paused" | "completed" | "failed";

const GROUPS: Record<StateFilter, readonly DownloadState[] | null> = {
  all: null,
  active: ["Probing", "Running", "Verifying", "Finalizing"],
  queued: ["Queued"],
  paused: ["Paused", "AwaitingRefresh"],
  completed: ["Completed"],
  failed: ["Failed", "Cancelled"],
};

export function matchesFilter(row: Pick<Row, "state" | "category">, f: StateFilter, category: string | null): boolean {
  const states = GROUPS[f];
  if (states && !states.includes(row.state)) return false;
  return category === null || row.category === category;
}

export function toRow(s: DownloadSummary, prev?: Row): Row {
  return {
    ...s,
    speed_bps: prev?.speed_bps ?? 0,
    eta_secs: prev?.eta_secs ?? null,
    protocol: prev?.protocol ?? null,
  };
}

/** Pure reducer for one live event; returns the same array when nothing changed. */
export function applyEvent(rows: Row[], index: Map<string, number>, evt: DownloadEvent): Row[] {
  switch (evt.type) {
    case "ProgressBatch": {
      let next: Row[] | null = null;
      for (const it of (evt as Extract<DownloadEvent, { type: "ProgressBatch" }>).items) {
        const i = index.get(it.id);
        if (i === undefined) continue;
        next ??= rows.slice();
        const cur = next[i] as Row;
        const patch: Row = {
          ...cur,
          downloaded_bytes: it.downloaded_bytes,
          speed_bps: it.speed_bps,
          eta_secs: it.eta_secs ?? null,
          protocol: it.protocol ?? cur.protocol,
        };
        if (it.total_bytes !== undefined) patch.total_bytes = it.total_bytes;
        next[i] = patch;
      }
      return next ?? rows;
    }
    case "StateChanged": {
      const e = evt as Extract<DownloadEvent, { type: "StateChanged" }>;
      const i = index.get(e.id);
      if (i === undefined) return rows;
      const next = rows.slice();
      const cur = next[i] as Row;
      next[i] = { ...cur, state: e.to, speed_bps: e.to === "Running" ? cur.speed_bps : 0 };
      return next;
    }
    case "Completed": {
      const e = evt as Extract<DownloadEvent, { type: "Completed" }>;
      const i = index.get(e.id);
      if (i === undefined) return rows;
      const next = rows.slice();
      const cur = next[i] as Row;
      next[i] = { ...cur, state: "Completed", downloaded_bytes: e.total_bytes, total_bytes: e.total_bytes, final_path: e.final_path, speed_bps: 0, eta_secs: null };
      return next;
    }
    case "DownloadFailed": {
      const e = evt as Extract<DownloadEvent, { type: "DownloadFailed" }>;
      const i = index.get(e.id);
      if (i === undefined) return rows;
      const next = rows.slice();
      const cur = next[i] as Row;
      next[i] = { ...cur, state: "Failed", error_code: e.code, error_message: e.message, speed_bps: 0, eta_secs: null };
      return next;
    }
    default:
      return rows;
  }
}

/** Reactive application state of the signed-in workspace. */
export class Workspace {
  scope = $state<Scope>("read");
  rows = $state.raw<Row[]>([]);
  /** Whether the list was loaded once. */
  loaded = $state(false);
  stats = $state.raw<StatsResponse | null>(null);
  link = $state<LinkStatus>("connecting");
  filter = $state<StateFilter>("all");
  category = $state<string | null>(null);
  query = $state("");
  searchHits = $state.raw<Row[] | null>(null);
  loadError = $state<string | null>(null);
  notice = $state<string | null>(null);
  globalBps = $state(0);

  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup cache, never read reactively
  private index = new Map<string, number>();
  private events: EventsClient;
  private searchTimer: ReturnType<typeof setTimeout> | null = null;
  private searchSeq = 0;
  /** Set when the daemon rejects our session (expired / revoked): the shell returns to login. */
  onSignedOut: () => void = () => {};

  constructor() {
    this.events = new EventsClient(
      (e) => this.onEvent(e),
      () => void this.resync(),
      (s) => (this.link = s),
    );
  }

  get canControl(): boolean {
    return this.scope === "control" || this.scope === "admin";
  }
  get isAdmin(): boolean {
    return this.scope === "admin";
  }

  /** How many downloads a filter shows, from the daemon's counts (the list may be longer than the page). */
  count(filter: StateFilter): number {
    return Object.entries(this.stats?.counts_by_state ?? {}).reduce(
      (sum, [state, n]) => (GROUPS[filter]?.includes(state as DownloadState) ?? true ? sum + n : sum),
      0,
    );
  }

  visible = $derived.by(() => {
    const base = this.searchHits ?? this.rows;
    return base.filter((r) => matchesFilter(r, this.filter, this.category));
  });

  start(scope: Scope): void {
    this.scope = scope;
    this.events.start();
  }

  stop(): void {
    this.events.stop();
    if (this.searchTimer !== null) clearTimeout(this.searchTimer);
    this.rows = [];
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup cache, never read reactively
    this.index = new Map();
    this.searchHits = null;
  }

  private reindex(): void {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup cache, never read reactively
    this.index = new Map(this.rows.map((r, i) => [r.id, i]));
  }

  private onEvent(evt: DownloadEvent): void {
    if (evt.type === "ProgressBatch") {
      this.globalBps = (evt as Extract<DownloadEvent, { type: "ProgressBatch" }>).global_bps;
    }
    if (evt.type === "StateChanged") this.recount(evt as Extract<DownloadEvent, { type: "StateChanged" }>);
    const next = applyEvent(this.rows, this.index, evt);
    if (next !== this.rows) this.rows = next;
    // New downloads appear via StateChanged/Queued for an unknown id: pick them up.
    if (evt.type === "StateChanged" && !this.index.has((evt as { id: string }).id)) void this.resync();
    if (evt.type === "Completed" || evt.type === "DownloadFailed") void this.loadStats();
  }

  /** Moves one download from its old state to the new one, so that the counts need no request. */
  private recount({ id, to }: { id: string; to: DownloadState }): void {
    const from = this.rows[this.index.get(id) ?? -1]?.state;
    if (!this.stats || !from || from === to) return;
    const counts = { ...this.stats.counts_by_state };
    counts[from] = Math.max(0, (counts[from] ?? 0) - 1);
    counts[to] = (counts[to] ?? 0) + 1;
    this.stats = { ...this.stats, counts_by_state: counts };
  }

  /** Full reload of the list and stats (initial load, reconnect, `Lagged`, after a mutation). */
  async resync(): Promise<void> {
    try {
      const all: Row[] = [];
      let cursor: string | undefined;
      while (all.length < MAX_ROWS) {
        const page = await api.list(PAGE, cursor);
        // eslint-disable-next-line svelte/prefer-svelte-reactivity -- plain lookup cache, never read reactively
        const prev = new Map(this.rows.map((r) => [r.id, r]));
        all.push(...page.items.map((s) => toRow(s, prev.get(s.id))));
        if (!page.next_cursor) break;
        cursor = page.next_cursor;
      }
      this.rows = all;
      this.reindex();
      this.loaded = true;
      this.loadError = null;
      await this.loadStats();
    } catch (err) {
      this.handleError(err, "Could not load downloads.");
    }
  }

  async loadStats(): Promise<void> {
    try {
      this.stats = await api.stats();
    } catch (err) {
      this.handleError(err, null);
    }
  }

  /** A 401 means the session ended (expiry, revocation): go back to the login screen. */
  handleError(err: unknown, fallback: string | null): string {
    if (err instanceof ApiError && err.status === 401) {
      this.onSignedOut();
      return "Your session ended. Sign in again.";
    }
    const msg =
      err instanceof ApiError
        ? err.status === 403
          ? "Your key's scope does not allow that."
          : err.message
        : (fallback ?? "Request failed.");
    if (fallback !== null) this.loadError = msg;
    return msg;
  }

  setQuery(q: string): void {
    this.query = q;
    if (this.searchTimer !== null) clearTimeout(this.searchTimer);
    const trimmed = q.trim();
    if (trimmed === "") {
      this.searchSeq++;
      this.searchHits = null;
      return;
    }
    this.searchTimer = setTimeout(() => void this.runSearch(trimmed), 250);
  }

  private async runSearch(q: string): Promise<void> {
    const seq = ++this.searchSeq;
    try {
      const res = await api.search(q);
      if (seq === this.searchSeq) this.searchHits = res.items.map((s) => toRow(s, this.rows[this.index.get(s.id) ?? -1]));
    } catch (err) {
      if (seq === this.searchSeq) this.notice = this.handleError(err, "Search failed.");
    }
  }

  /** Runs a mutation, surfaces failures, and refreshes state. */
  async act(fn: () => Promise<unknown>, done?: string): Promise<boolean> {
    try {
      await fn();
      if (done) this.notice = done;
      await this.resync();
      return true;
    } catch (err) {
      this.notice = this.handleError(err, "Request failed.");
      return false;
    }
  }
}
