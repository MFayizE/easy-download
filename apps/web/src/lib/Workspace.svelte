<script lang="ts">
  import { tick } from "svelte";
  import AddUrlDialog from "./AddUrlDialog.svelte";
  import DetailPane from "./DetailPane.svelte";
  import DownloadTable from "./DownloadTable.svelte";
  import FilterBar from "./FilterBar.svelte";
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
  import RemoveDialog from "./RemoveDialog.svelte";
  import SettingsDialog from "./SettingsDialog.svelte";
  import { api } from "./api";
  import { formatSpeed } from "./format";
  import { systemDark } from "./media";
  import { Workspace } from "./store.svelte";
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
  let sharedUrl = $state("");
  let settingsOpen = $state(false);

  // PWA Web Share Target: when launched via OS Share sheet (`?url=...` or `?text=...`),
  // prefill AddUrlDialog and clean the query string without reloading.
  $effect(() => {
    if (!ws.canControl) return;
    const params = new URLSearchParams(location.search);
    const candidate = [params.get("url"), params.get("text")]
      .flatMap((v) => (v ? (v.match(/https?:\/\/\S+/gi) ?? []) : []))
      .find(Boolean);
    if (candidate) {
      sharedUrl = candidate;
      adding = true;
      history.replaceState(null, "", location.pathname + location.hash);
    }
  });
  /** The download that the open question is about. */
  let removing = $state.raw<Row | null>(null);
  let theme = $state<"auto" | "light" | "dark">("auto");
  let dark = $derived(theme === "auto" ? systemDark.current : theme === "dark");

  $effect(() => {
    const root = document.documentElement;
    if (theme === "auto") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", theme);
  });

  async function addUrls(urls: string[], paused: boolean): Promise<string[]> {
    const refused: string[] = [];
    let reason = "";
    for (const url of urls) {
      try {
        await api.add(url, paused);
      } catch (err) {
        refused.push(url);
        reason = ws.handleError(err, "Could not add the download.");
      }
    }
    await ws.resync();
    const added = urls.length - refused.length;
    const done = added === 1 ? "Download added." : `${added} downloads added.`;
    ws.notice = refused.length === 0 ? done : reason;
    return refused;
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

  /** The focused button goes away with the details, so the focus moves to the list. */
  async function closeDetails() {
    selectedId = null;
    await tick();
    if (document.activeElement === document.body) document.querySelector<HTMLElement>("[data-focus-fallback]")?.focus();
  }

  async function remove(row: Row) {
    removing = null;
    const done = await ws.act(() => api.remove(row.id, false), "Removed from the list.");
    if (done && selectedId === row.id) await closeDetails();
  }

  let empty = $derived(
    ws.loadError ?? (ws.query.trim() ? "No downloads match your search." : "No downloads here yet."),
  );
</script>

<div class="app">
  <header class="toolbar" role="toolbar" aria-label="Main toolbar">
    <span class="brand"><BrandMark wordmark size={22} /></span>
    <div class="group commands">
      {#if ws.canControl}
        <button class="btn primary" type="button" onclick={() => (adding = true)}><Icon name="plus" size={16} /> Add</button>
        <button class="btn icon-only" type="button" aria-label="Pause all" title="Pause all" onclick={() => void ws.act(() => api.pauseAll(), "Paused all active downloads.")}><Icon name="pause" size={16} /></button>
        <button class="btn icon-only" type="button" aria-label="Resume all" title="Resume all" onclick={() => void ws.act(() => api.resumeAll(), "Resumed all paused downloads.")}><Icon name="play" size={16} /></button>
      {:else}
        <span class="badge" title="This key can only view"><Icon name="eye" size={16} /> view only</span>
      {/if}
    </div>
    <label class="search">
      <span class="sr-only">Search history</span>
      <Icon name="search" size={16} />
      <input type="search" class="input" placeholder="Search" value={ws.query} oninput={(e) => ws.setQuery(e.currentTarget.value)} />
    </label>
    <div class="group status">
      <span class="num" title="Speed of all downloads">{formatSpeed(ws.globalBps)}</span>
      <span class={`link ${ws.link}`} role="status" aria-label={`Live updates: ${ws.link}`} title={`Live updates: ${ws.link}`}>
        <Icon name={ws.link === "live" ? "connection" : ws.link === "closed" ? "alert" : "refresh"} size={16} />
        <span class="link-text">{ws.link}</span>
      </span>
      {#if ws.canControl}<span class="badge scope" title="What your key may do" aria-label={`Key scope ${scope}`}>{scope}</span>{/if}
    </div>
    <div class="group">
      <button class="btn ghost icon-only" type="button" aria-label="Toggle theme" title={dark ? "Light theme" : "Dark theme"} onclick={() => (theme = dark ? "light" : "dark")}>
        <Icon name={dark ? "sun" : "moon"} size={16} />
      </button>
      {#if ws.isAdmin}
        <button class="btn ghost icon-only" type="button" aria-label="Settings" title="Settings" onclick={() => (settingsOpen = true)}><Icon name="settings" size={16} /></button>
      {/if}
      <button class="btn ghost" type="button" onclick={() => void signOut()}>Sign out</button>
    </div>
  </header>

  <div class="main">
    <FilterBar {ws} />
    <section class="content">
      <DownloadTable rows={ws.visible} {selectedId} onSelect={(row) => (selectedId = row.id)} emptyMessage={empty} />
      {#if selected}
        {#key selected.id}
          <DetailPane
            row={selected}
            canControl={ws.canControl}
            onAct={(run, done) => void ws.act(run, done)}
            onRemove={() => (removing = selected)}
            onClose={() => void closeDetails()}
          />
        {/key}
      {/if}
    </section>
  </div>

  {#if ws.notice}
    <div class="toast" role="status">
      <span>{ws.notice}</span>
      <button class="btn ghost icon-only" type="button" aria-label="Dismiss" onclick={() => (ws.notice = null)}><Icon name="close" size={16} /></button>
    </div>
  {/if}
</div>

{#if adding}
  <AddUrlDialog
    initialText={sharedUrl}
    onAdd={addUrls}
    onClose={() => {
      adding = false;
      sharedUrl = "";
    }}
  />
{/if}
{#if settingsOpen}
  <SettingsDialog onClose={() => (settingsOpen = false)} onError={(e) => ws.handleError(e, "Request failed.")} />
{/if}
{#if removing}
  {@const row = removing}
  <RemoveDialog {row} onCancel={() => (removing = null)} onConfirm={() => void remove(row)} />
{/if}

<style>
  .app {
    height: 100%;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .toolbar {
    min-height: var(--toolbar-h);
    flex-shrink: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-3);
    padding: var(--sp-2) var(--sp-4);
    background: var(--bg-surface);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .brand {
    margin-right: var(--sp-2);
  }
  .group {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .search {
    position: relative;
    flex: 1 1 140px;
    max-width: 280px;
  }
  .search > :global(.icon) {
    position: absolute;
    left: 10px;
    top: calc(50% - 8px);
    color: var(--text-muted);
    pointer-events: none;
  }
  .search input {
    width: 100%;
    padding-left: 32px;
  }
  .status {
    margin-left: auto;
    font-size: var(--fs-sm);
  }
  .status .num {
    min-width: 72px;
    font-weight: var(--fw-semibold);
  }
  .badge {
    text-transform: capitalize;
  }
  .link {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 2px 8px;
    border-radius: var(--radius-pill);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    text-transform: capitalize;
  }
  .link.live {
    background: var(--status-success-bg);
    color: var(--status-success);
  }
  .link.reconnecting,
  .link.connecting {
    background: var(--status-warning-bg);
    color: var(--status-warning);
  }
  .link.closed {
    background: var(--status-danger-bg);
    color: var(--status-danger);
  }
  .main {
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .content {
    position: relative;
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .toast {
    position: fixed;
    bottom: var(--sp-4);
    left: 50%;
    transform: translateX(-50%);
    width: max-content;
    max-width: calc(100vw - 24px);
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-1) var(--sp-1) var(--sp-3);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    overflow-wrap: anywhere;
    z-index: 20;
  }
  @media (max-width: 899px) {
    .status .num {
      min-width: 0;
    }
    .link-text,
    .scope {
      display: none;
    }
  }
  /* Two rows: the name with the commands, then the search with the rest. */
  @media (max-width: 719px) {
    .toolbar {
      gap: var(--sp-2);
    }
    .commands {
      margin-left: auto;
    }
    .search {
      flex-basis: 96px;
      max-width: none;
    }
    .group {
      gap: var(--sp-1);
    }
    .main {
      flex-direction: column;
    }
  }
</style>
