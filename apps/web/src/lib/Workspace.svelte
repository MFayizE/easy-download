<script lang="ts">
  import { tick } from "svelte";
  import AddUrlDialog from "./AddUrlDialog.svelte";
  import { api } from "./api";
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
  import Menu, { type MenuItem } from "./components/Menu.svelte";
  import DeckBar from "./DeckBar.svelte";
  import DetailPane from "./DetailPane.svelte";
  import DownloadTable from "./DownloadTable.svelte";
  import EmptyList from "./EmptyList.svelte";
  import FilterBar from "./FilterBar.svelte";
  import { FILTERS } from "./filters";
  import { narrow, systemDark } from "./media";
  import RemoveDialog from "./RemoveDialog.svelte";
  import SettingsDialog from "./SettingsDialog.svelte";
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

  let title = $derived.by(() => {
    if (ws.query.trim() !== "") return "Search results";
    const state = FILTERS.find((f) => f.id === ws.filter)?.label ?? "";
    if (ws.category === null) return state;
    const type = ws.category.charAt(0).toUpperCase() + ws.category.slice(1);
    return ws.filter === "all" ? type : `${type}, ${state.toLowerCase()}`;
  });

  /** What is not about one download. A phone has no sidebar, so there it is a menu. */
  let general = $derived<MenuItem[]>([
    ...(ws.isAdmin
      ? [{ label: "Settings", icon: "settings" as const, run: () => (settingsOpen = true) }]
      : []),
    {
      label: dark ? "Light theme" : "Dark theme",
      icon: dark ? "sun" : "moon",
      run: () => (theme = dark ? "light" : "dark"),
    },
    { label: "Sign out", icon: "lock", run: () => void signOut() },
  ]);
  let menu = $state<{ x: number; y: number } | null>(null);
  let menuWasOpen = false;

  function openMenu(e: MouseEvent & { currentTarget: HTMLElement }) {
    const { left, bottom } = e.currentTarget.getBoundingClientRect();
    menu = menuWasOpen ? null : { x: left, y: bottom + 4 };
    menuWasOpen = false;
  }
</script>

<div class="app">
  <div class="window">
    {#if !narrow.current}
      <div class="side">
        <span class="brand"><BrandMark wordmark size={22} /></span>
        <FilterBar {ws} />
        <div class="foot">
          {#each general as item (item.label)}
            <button type="button" onclick={item.run}>
              {#if item.icon}<Icon name={item.icon} size={16} />{/if}
              {item.label}
            </button>
          {/each}
        </div>
      </div>
    {/if}

    <div class="content">
      <header class="topbar" role="toolbar" aria-label="Main toolbar">
        {#if narrow.current}<BrandMark size={26} />{/if}
        <label class="search">
          <span class="sr-only">Search the downloads</span>
          <Icon name="search" size={16} />
          <input
            type="search"
            class="input"
            placeholder="Search"
            value={ws.query}
            oninput={(e) => ws.setQuery(e.currentTarget.value)}
          />
        </label>
        {#if ws.canControl}
          <button class="btn primary" type="button" onclick={() => (adding = true)}>
            <Icon name="plus" size={16} /> Add
          </button>
        {:else}
          <span class="badge" title="This key can only view"><Icon name="eye" size={16} /> view only</span>
        {/if}
        {#if narrow.current}
          <button
            type="button"
            class="btn ghost icon-only"
            aria-label="Menu"
            aria-haspopup="menu"
            aria-expanded={menu !== null}
            onpointerdown={() => (menuWasOpen = menu !== null)}
            onclick={openMenu}
          >
            <Icon name="more" size={20} />
          </button>
        {/if}
      </header>
      {#if narrow.current}<FilterBar {ws} />{/if}

      <main class="sheet">
        <div class="list">
          <div class="viewbar">
            <h1>{title}</h1>
            <span class="total num" role="status">{ws.visible.length.toLocaleString()}</span>
          </div>
          {#if ws.visible.length > 0}
            <DownloadTable rows={ws.visible} {selectedId} onSelect={(row) => (selectedId = row.id)} />
          {:else}
            <EmptyList {ws} onAdd={() => (adding = true)} />
          {/if}
        </div>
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
      </main>
    </div>
  </div>
  <DeckBar {ws} />

  {#if ws.notice}
    <div class="toast" role="status">
      <span>{ws.notice}</span>
      <button
        class="btn ghost icon-only small"
        type="button"
        aria-label="Dismiss"
        onclick={() => (ws.notice = null)}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  {/if}
</div>

{#if menu}
  <Menu {...menu} label="Menu" items={general} onClose={() => (menu = null)} />
{/if}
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
  <SettingsDialog
    onClose={() => (settingsOpen = false)}
    onError={(e) => ws.handleError(e, "Request failed.")}
  />
{/if}
{#if removing}
  {@const row = removing}
  <RemoveDialog {row} onCancel={() => (removing = null)} onConfirm={() => void remove(row)} />
{/if}

<style>
  .app {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-app);
  }
  .window {
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .side {
    display: flex;
    flex: none;
    flex-direction: column;
    width: var(--sidebar-w);
  }
  .brand {
    display: flex;
    flex: none;
    align-items: center;
    height: var(--topbar-h);
    padding: 0 18px;
  }
  .foot {
    display: flex;
    flex-direction: column;
    gap: 1px;
    padding: var(--sp-2);
  }
  .foot button {
    display: flex;
    align-items: center;
    gap: 10px;
    height: 30px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .foot button:hover {
    background: var(--bg-subtle);
    color: var(--text-primary);
  }
  .foot button:focus-visible {
    outline-offset: -2px;
  }
  .foot button > :global(.icon) {
    color: var(--text-muted);
  }
  .content {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .topbar {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-2);
    height: var(--topbar-h);
    padding: 0 var(--sp-3) 0 0;
  }
  .search {
    position: relative;
    display: flex;
    flex: 1;
    align-items: center;
    max-width: 560px;
    margin-right: auto;
  }
  .search > :global(.icon) {
    position: absolute;
    left: 11px;
    color: var(--text-muted);
    pointer-events: none;
  }
  .search input {
    width: 100%;
    height: 34px;
    padding-left: 36px;
  }
  /* The list lies on the page like a sheet: the lines are at its top and its left side only. */
  .sheet {
    display: flex;
    flex: 1;
    min-height: 0;
    border: solid var(--line-hairline);
    border-width: var(--hairline) 0 0 var(--hairline);
    border-top-left-radius: var(--radius-lg);
    background: var(--bg-surface);
    overflow: hidden;
  }
  .list {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .viewbar {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-2);
    height: var(--viewbar-h);
    padding: 0 var(--sp-4);
  }
  h1 {
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
  }
  .total {
    color: var(--text-muted);
    font-size: var(--fs-sm);
  }
  .toast {
    position: fixed;
    right: var(--sp-3);
    bottom: calc(var(--deck-h) + var(--sp-3));
    z-index: 20;
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: min(440px, 100vw - 2 * var(--sp-3));
    min-height: 40px;
    padding: 6px 8px 6px var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 8px;
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  @media (pointer: coarse) {
    .foot button {
      height: 40px;
    }
  }
  @media (max-width: 979px) {
    .sheet {
      flex-direction: column;
    }
  }
  @media (max-width: 719px) {
    .topbar {
      height: 56px;
      padding: 0 var(--sp-3);
    }
    .search input {
      height: 40px;
    }
    .sheet {
      border-left: 0;
      border-top-left-radius: 0;
    }
    /* The chosen entry of the strip above says the same. */
    .viewbar {
      position: absolute;
      width: 1px;
      height: 1px;
      padding: 0;
      overflow: hidden;
      clip-path: inset(50%);
    }
  }
</style>
