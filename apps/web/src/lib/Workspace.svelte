<script lang="ts">
  import AddUrlDialog from "./AddUrlDialog.svelte";
  import DownloadTable from "./DownloadTable.svelte";
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
  import PeersPanel from "./PeersPanel.svelte";
  import SettingsDialog from "./SettingsDialog.svelte";
  import { api } from "./api";
  import { formatBytes, formatSpeed } from "./format";
  import { Workspace, type StateFilter } from "./store.svelte";
  import type { Row, Scope } from "./types";

  let { scope, onSignedOut }: { scope: Scope; onSignedOut: (reason: string | null) => void } = $props();

  const ws = new Workspace();
  ws.onSignedOut = () => {
    ws.stop();
    onSignedOut("Your session ended. Sign in again.");
  };
  // Starts once, and tears the event stream down when the component goes away.
  $effect(() => {
    ws.start(scope);
    void ws.resync();
    return () => ws.stop();
  });

  let selectedId = $state<string | null>(null);
  let selected = $derived(ws.visible.find((r) => r.id === selectedId) ?? ws.rows.find((r) => r.id === selectedId) ?? null);
  let adding = $state(false);
  let settingsOpen = $state(false);
  let detailTab = $state<"overview" | "peers">("overview");
  let theme = $state<"auto" | "light" | "dark">("auto");

  $effect(() => {
    const root = document.documentElement;
    if (theme === "auto") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
  });

  const FILTERS: { id: StateFilter; label: string }[] = [
    { id: "all", label: "All" },
    { id: "active", label: "Active" },
    { id: "queued", label: "Queued" },
    { id: "paused", label: "Paused" },
    { id: "completed", label: "Completed" },
    { id: "failed", label: "Failed" },
  ];

  function count(f: StateFilter): number {
    const c = ws.stats?.counts_by_state ?? {};
    const sum = (...names: string[]) => names.reduce((a, n) => a + (c[n] ?? 0), 0);
    switch (f) {
      case "all":
        return Object.values(c).reduce((a, n) => a + n, 0);
      case "active":
        return sum("Probing", "Running", "Verifying", "Finalizing");
      case "queued":
        return sum("Queued");
      case "paused":
        return sum("Paused", "AwaitingRefresh");
      case "completed":
        return sum("Completed");
      default:
        return sum("Failed", "Cancelled");
    }
  }

  async function addUrls(urls: string[], paused: boolean): Promise<boolean> {
    let ok = true;
    for (const url of urls) {
      try {
        await api.add(url, paused);
      } catch (err) {
        ok = false;
        ws.notice = ws.handleError(err, "Could not add the download.");
      }
    }
    await ws.resync();
    if (ok) ws.notice = urls.length === 1 ? "Download added." : `${urls.length} downloads added.`;
    return ok;
  }

  async function signOut() {
    try {
      await api.logout();
    } catch {
      // The cookie is cleared server-side on a best-effort basis; drop local state regardless.
    }
    ws.stop();
    onSignedOut(null);
  }

  function select(row: Row) {
    selectedId = row.id;
  }

  const canPause = (r: Row) => ["Queued", "Probing", "Running"].includes(r.state);
  const canResume = (r: Row) => ["Paused", "Failed", "AwaitingRefresh"].includes(r.state);
  const canCancel = (r: Row) => !["Completed", "Cancelled", "Failed"].includes(r.state);

  let empty = $derived(
    ws.loadError ?? (ws.query.trim() ? "No downloads match your search." : "No downloads here yet."),
  );
</script>

<div class="app">
  <header class="toolbar" role="toolbar" aria-label="Main toolbar">
    <span class="brand"><BrandMark wordmark size={22} /></span>
    {#if ws.canControl}
      <button class="btn primary" type="button" onclick={() => (adding = true)}><Icon name="plus" size={16} /> Add</button>
      <button class="btn icon-only" type="button" aria-label="Pause all" title="Pause all" onclick={() => void ws.act(() => api.pauseAll(), "Paused all active downloads.")}><Icon name="pause" size={16} /></button>
      <button class="btn icon-only" type="button" aria-label="Resume all" title="Resume all" onclick={() => void ws.act(() => api.resumeAll(), "Resumed all paused downloads.")}><Icon name="play" size={16} /></button>
    {:else}
      <span class="badge" title="This key can only view">view only</span>
    {/if}
    <label class="search">
      <span class="sr-only">Search history</span>
      <Icon name="search" size={16} />
      <input type="search" placeholder="Search" value={ws.query} oninput={(e) => ws.setQuery(e.currentTarget.value)} />
    </label>
    <span class="spacer"></span>
    <span class="muted num" title="Global speed">{formatSpeed(ws.globalBps)}</span>
    <span class={`link ${ws.link}`} role="status" aria-label={`Live updates: ${ws.link}`}>{ws.link === "live" ? "live" : ws.link}</span>
    <span class="badge" aria-label={`Key scope ${scope}`}>{scope}</span>
    <button class="btn icon-only" type="button" aria-label="Toggle theme" title="Toggle theme" onclick={() => (theme = theme === "dark" ? "light" : "dark")}>
      <Icon name={theme === "dark" ? "sun" : "moon"} size={16} />
    </button>
    {#if ws.isAdmin}
      <button class="btn icon-only" type="button" aria-label="Settings" title="Settings" onclick={() => (settingsOpen = true)}><Icon name="settings" size={16} /></button>
    {/if}
    <button class="btn" type="button" onclick={() => void signOut()}>Sign out</button>
  </header>

  <div class="main">
    <nav class="sidebar" aria-label="Filters">
      <ul>
        {#each FILTERS as f (f.id)}
          <li>
            <button type="button" class="nav" class:active={ws.filter === f.id} aria-current={ws.filter === f.id ? "true" : undefined} onclick={() => (ws.filter = f.id)}>
              <span>{f.label}</span><span class="num muted">{count(f.id)}</span>
            </button>
          </li>
        {/each}
      </ul>
      {#if ws.stats && Object.keys(ws.stats.counts_by_category).length > 0}
        <h2>Categories</h2>
        <ul>
          <li>
            <button type="button" class="nav" class:active={ws.category === null} onclick={() => (ws.category = null)}><span>Any</span></button>
          </li>
          {#each Object.entries(ws.stats.counts_by_category) as [cat, n] (cat)}
            <li>
              <button type="button" class="nav" class:active={ws.category === cat} onclick={() => (ws.category = cat)}>
                <span>{cat}</span><span class="num muted">{n}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    </nav>

    <section class="content">
      <DownloadTable rows={ws.visible} selectedId={selectedId} onSelect={select} emptyMessage={empty} />

      {#if selected}
        <aside class="detail" aria-label="Download details">
          <div class="detail-head">
            <strong class="name" title={selected.filename}>{selected.filename}</strong>
            <span class="muted">{selected.state}</span>
            <span class="spacer"></span>
            {#if ws.canControl}
              {#if canPause(selected)}
                <button class="btn" type="button" onclick={() => selected && void ws.act(() => api.pause(selected.id))}><Icon name="pause" size={16} /> Pause</button>
              {/if}
              {#if canResume(selected)}
                <button class="btn" type="button" onclick={() => selected && void ws.act(() => api.resume(selected.id))}><Icon name="play" size={16} /> Resume</button>
              {/if}
              {#if canCancel(selected)}
                <button class="btn" type="button" onclick={() => selected && void ws.act(() => api.cancel(selected.id))}><Icon name="ban" size={16} /> Cancel</button>
              {/if}
              <button class="btn danger" type="button" onclick={() => selected && void ws.act(async () => { await api.remove(selected.id, false); selectedId = null; }, "Removed from the list.")}><Icon name="trash" size={16} /> Remove</button>
            {/if}
            <button class="btn icon-only" type="button" aria-label="Close details" onclick={() => (selectedId = null)}><Icon name="close" size={16} /></button>
          </div>
          <div class="tabs" role="tablist" aria-label="Detail sections">
            <button type="button" role="tab" class="tab" class:active={detailTab === "overview"} aria-selected={detailTab === "overview"} onclick={() => (detailTab = "overview")}>Overview</button>
            <button type="button" role="tab" class="tab" class:active={detailTab === "peers"} aria-selected={detailTab === "peers"} onclick={() => (detailTab = "peers")}>Peers</button>
          </div>
          <div class="detail-body" role="tabpanel">
            {#if detailTab === "overview"}
              <dl>
                <dt>URL</dt><dd class="mono ellipsis" title={selected.original_url}>{selected.original_url}</dd>
                <dt>Destination</dt><dd class="mono ellipsis" title={selected.final_path ?? selected.dest_dir}>{selected.final_path ?? selected.dest_dir}</dd>
                <dt>Progress</dt><dd class="num">{formatBytes(selected.downloaded_bytes)} / {formatBytes(selected.total_bytes ?? null)}</dd>
                <dt>Category</dt><dd>{selected.category}</dd>
                {#if selected.error_code}<dt>Error</dt><dd class="err">{selected.error_code}</dd>{/if}
              </dl>
            {:else}
              <PeersPanel id={selected.id} />
            {/if}
          </div>
        </aside>
      {/if}
    </section>
  </div>

  {#if ws.notice}
    <div class="toast" role="status">
      <span>{ws.notice}</span>
      <button class="btn icon-only" type="button" aria-label="Dismiss" onclick={() => (ws.notice = null)}><Icon name="close" size={16} /></button>
    </div>
  {/if}
</div>

{#if adding}
  <AddUrlDialog onAdd={addUrls} onClose={() => (adding = false)} />
{/if}
{#if settingsOpen}
  <SettingsDialog onClose={() => (settingsOpen = false)} onError={(e) => ws.handleError(e, "Request failed.")} />
{/if}

<style>
  .app {
    height: 100%;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .toolbar {
    height: var(--toolbar-h);
    flex-shrink: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: 0 var(--sp-3);
    background: var(--bg-surface);
    border-bottom: var(--hairline) solid var(--line-strong);
    overflow-x: auto;
  }
  .brand {
    margin-right: var(--sp-2);
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .search {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    margin-left: var(--sp-2);
  }
  .search input {
    width: 200px;
  }
  .badge {
    padding: 2px var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    font-size: var(--fs-xs);
    text-transform: uppercase;
  }
  .link {
    font-size: var(--fs-xs);
  }
  .link.live {
    color: var(--status-success);
  }
  .link.reconnecting,
  .link.connecting {
    color: var(--status-warning);
  }
  .link.closed {
    color: var(--status-danger);
  }
  .main {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .sidebar {
    width: var(--sidebar-w);
    flex-shrink: 0;
    overflow-y: auto;
    padding: var(--sp-2);
    background: var(--bg-subtle);
    border-right: var(--hairline) solid var(--line-hairline);
  }
  .sidebar h2 {
    margin: var(--sp-3) var(--sp-2) var(--sp-1);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
    text-transform: uppercase;
  }
  .sidebar ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .nav {
    width: 100%;
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: var(--sp-1) var(--sp-2);
    background: none;
    border: 0;
    border-radius: var(--radius-sm);
    cursor: pointer;
    text-align: left;
  }
  .nav:hover {
    background: var(--bg-hover);
  }
  .nav.active {
    background: var(--bg-selected);
    font-weight: var(--fw-medium);
  }
  .content {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }
  .detail {
    flex-shrink: 0;
    height: 240px;
    display: flex;
    flex-direction: column;
    background: var(--bg-surface);
    border-top: var(--hairline) solid var(--line-strong);
  }
  .detail-head {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    overflow-x: auto;
  }
  .name {
    max-width: 40ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .tabs {
    display: flex;
    padding: 0 var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .tab {
    padding: var(--sp-1) var(--sp-3);
    background: none;
    border: 0;
    border-bottom: 2px solid transparent;
    cursor: pointer;
  }
  .tab.active {
    border-bottom-color: var(--accent);
    font-weight: var(--fw-medium);
  }
  .detail-body {
    flex: 1;
    overflow: auto;
    padding: var(--sp-3);
  }
  dl {
    display: grid;
    grid-template-columns: 120px minmax(0, 1fr);
    gap: var(--sp-1) var(--sp-3);
    margin: 0;
  }
  dt {
    color: var(--text-secondary);
  }
  dd {
    margin: 0;
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .err {
    color: var(--status-danger);
  }
  .toast {
    position: fixed;
    bottom: var(--sp-4);
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    z-index: 20;
  }
  @media (max-width: 720px) {
    .sidebar {
      display: none;
    }
    .search input {
      width: 120px;
    }
  }
</style>
