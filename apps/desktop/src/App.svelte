<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "./lib/brand/Icon.svelte";
  import AddUrlDialog from "./lib/components/AddUrlDialog.svelte";
  import CommandPalette from "./lib/components/CommandPalette.svelte";
  import DeleteFilesDialog from "./lib/components/DeleteFilesDialog.svelte";
  import DownloadTable from "./lib/components/DownloadTable.svelte";
  import EmptyDeck from "./lib/components/EmptyDeck.svelte";
  import HandoffDialog from "./lib/components/HandoffDialog.svelte";
  import InspectorHost from "./lib/components/InspectorHost.svelte";
  import PowerCountdownModal from "./lib/components/PowerCountdownModal.svelte";
  import RefreshDialog from "./lib/components/RefreshDialog.svelte";
  import RelinkDialog from "./lib/components/RelinkDialog.svelte";
  import SettingsModal from "./lib/components/SettingsModal.svelte";
  import ShortcutSheetModal from "./lib/components/ShortcutSheetModal.svelte";
  import Sidebar from "./lib/components/Sidebar.svelte";
  import StatusBar from "./lib/components/StatusBar.svelte";
  import ToastStack from "./lib/components/ToastStack.svelte";
  import Toolbar from "./lib/components/Toolbar.svelte";
  import { Deck } from "./lib/deck.svelte";
  import { setupHint, type SetupHint } from "./lib/browsers";
  import { playCompletionChime } from "./lib/chime";
  import { openDialogs } from "./lib/focusTrap";
  import { Inspector } from "./lib/inspector.svelte";
  import { messageOf } from "./lib/errors";
  import { api } from "./lib/ipc";
  import { Notices } from "./lib/notices.svelte";
  import { paletteCommands } from "./lib/paletteCommands";
  import { Preferences } from "./lib/preferences.svelte";
  import type { RowActions } from "./lib/rowActions";
  import { loadUxPrefs } from "./lib/settingsBackup";
  import type { SettingsTarget } from "./lib/settingsIndex";
  import { shortcutOf, type ShortcutId } from "./lib/shortcuts";
  import { isAddable } from "./lib/smartAdd";
  import { applyTheme } from "./lib/theme";
  import type {
    DiskSpaceView,
    DownloadRow,
    HandoffResult,
    PortableStatus,
    PowerCountdownPayload,
    SessionPowerAction,
  } from "./lib/types";
  import { selectSingle } from "./lib/windowCache";

  /** No event reports a change of the connection cost; the daemon looks every 15 s as well. */
  const STATS_POLL_MS = 15_000;
  const WIDE_WINDOW_PX = 1400;

  const prefs = new Preferences();
  const notices = new Notices(prefs);
  const deck = new Deck(prefs, notices);
  const inspector = new Inspector();
  deck.onChanged = (id) => void inspector.reload(id);

  let portable = $state<PortableStatus | null>(null);
  let diskSpace = $state<DiskSpaceView | null>(null);
  let filterToday = $state(false);
  let filterLarge = $state(false);
  let powerAction = $state<SessionPowerAction>("none");
  let powerCountdown = $state<PowerCountdownPayload | null>(null);
  let clipboardUrl = $state<string | null>(null);
  let clipboardHistory = $state<string[]>([]);
  let clipMenuOpen = $state(false);
  let searchInput = $state<HTMLInputElement | null>(null);
  let viewportWidth = $state(window.innerWidth);
  let setup = $state.raw<SetupHint | null>(null);

  // Open dialogs. A value is what the dialog is about.
  let addText = $state<string | null>(null);
  let settingsAt = $state<SettingsTarget | null>(null);
  let refreshRow = $state<DownloadRow | null>(null);
  let relinkRow = $state<DownloadRow | null>(null);
  let handoffRows = $state.raw<DownloadRow[]>([]);
  let deleteIds = $state<string[] | null>(null);
  let paletteOpen = $state(false);
  let shortcutsOpen = $state(false);

  const isPortable = $derived(
    portable?.portable === true ||
      (deck.connection.state === "connected" && deck.connection.portable === true),
  );
  const dock = $derived(viewportWidth >= WIDE_WINDOW_PX ? "right" : prefs.drawerDock);
  const drawerShown = $derived(
    prefs.drawerOpen && inspector.id !== null && deck.rowMap.has(inspector.id),
  );
  const coveredPx = $derived(drawerShown && dock === "bottom" ? prefs.drawerHeight : 0);
  const visibleRowOrder = $derived.by(() => {
    if (!filterToday && !filterLarge) return deck.rowOrder;
    const todayStart = new Date();
    todayStart.setHours(0, 0, 0, 0);
    const todayMs = todayStart.getTime();
    const LARGE_BYTES = 100 * 1024 * 1024;
    return deck.rowOrder.filter((id) => {
      const row = deck.rowMap.get(id);
      if (!row) return false;
      if (filterLarge && (row.totalBytes ?? row.downloadedBytes) < LARGE_BYTES) return false;
      if (filterToday && row.createdAt < todayMs) return false;
      return true;
    });
  });

  const emptyMessage = $derived.by(() => {
    if (deck.searching) return `No downloads match “${deck.search.trim()}”`;
    if (filterToday || filterLarge) return "No downloads match the active quick filters.";
    return deck.loaded ? "No downloads in this view." : "Waiting for the download daemon…";
  });

  $effect(() => {
    applyTheme(prefs.theme);
    document.documentElement.setAttribute("data-density", prefs.density);
  });

  // --- Actions -------------------------------------------------------------------------------

  const openAdd = (text = "") => {
    addText = text;
  };

  async function retryConnection() {
    const state = await notices.attempt(api.retryDaemon(), "The daemon does not answer.");
    if (!state) return;
    deck.connection = state;
    if (state.state === "connected") await deck.refresh();
  }

  /** Refreshes the list, and the inspector if it shows this download. */
  async function reloadAfter<T>(id: string, action: Promise<T>): Promise<T> {
    const result = await action;
    await deck.refresh();
    void inspector.reload(id);
    return result;
  }

  async function toggleBasket() {
    const shown = await notices.attempt(api.toggleDropBasket(), "Could not toggle drop basket.");
    if (shown !== null) prefs.dropBasketEnabled = shown;
  }

  async function chooseDefaultFolder() {
    const picked = await notices.attempt(api.pickDirectory(), "No folder was chosen.");
    if (!picked?.path) return;
    const saved = await notices.attempt(
      api.updateSettings({ defaultDestDir: picked.path }),
      "The folder could not be saved.",
    );
    if (saved) notices.show(`New downloads go to ${saved.defaultDestDir}`, "ok");
  }

  function showInspector(id: string | null) {
    prefs.update({ drawerOpen: id !== null });
    deck.pinnedId = id;
    inspector.show(id);
  }

  function inspect(row: DownloadRow) {
    const index = deck.cache.indexOf(row.id);
    if (index >= 0) {
      deck.focusedIndex = index;
      deck.selection = selectSingle(row.id, index);
    }
    showInspector(row.id);
    notices.announce(`Inspecting ${row.filename} (${row.state})`);
  }

  function toggleInspector() {
    const id = prefs.drawerOpen ? null : deck.targets()[0];
    if (id !== undefined) showInspector(id);
  }

  function setPowerAction(action: SessionPowerAction) {
    powerAction = action;
    void notices.attempt(api.setPowerAction(action), "The action could not be set.");
  }

  async function setSpeedLimit(maxBps: number | null) {
    const saved = await notices.attempt(
      api.updateSettings({ globalMaxBps: maxBps }),
      "Could not update the speed limit.",
    );
    if (saved) {
      void deck.loadStats();
      notices.show(
        maxBps === null ? "Speed limit removed." : `Speed limit set to ${Math.round(maxBps / 1000)} KB/s.`,
        "ok",
      );
    }
  }

  function handedOff(results: HandoffResult[]) {
    const withheld = [...new Set(results.flatMap((r) => r.withheldHeaders))];
    const what = results.length > 1 ? `Sent ${results.length} downloads` : "Sent";
    const notSent =
      withheld.length > 0 ? ` Not sent: ${withheld.join(", ")}. The site may need them.` : "";
    notices.show(`${what} to ${results[0]?.handoff.remoteLabel}.${notSent}`, "ok");
    void deck.refresh();
    if (inspector.id) void inspector.reload(inspector.id);
  }

  const actions: RowActions = {
    inspect,
    togglePause: (row) => void deck.togglePause(row),
    pause: (ids) => void deck.pause(ids),
    resume: (ids) => void deck.resume(ids),
    open: (id) =>
      void api.openFile(id).catch((err: unknown) => {
        notices.show(messageOf(err, "Could not open the file."), "err");
        // The file may be gone, and then the list says so.
        void deck.refresh();
      }),
    reveal: (id) =>
      void notices.attempt(api.revealInFolder(id), "Could not show the file in its folder."),
    refresh: (row) => (refreshRow = row),
    relink: (row) => (relinkRow = row),
    handOff: (rows) => (handoffRows = rows),
    copyUrls: (rows) =>
      void notices.copy(
        rows.map((r) => r.url).join("\n"),
        rows.length === 1 ? "Copied URL" : `Copied ${rows.length} URLs`,
      ),
    cancel: (ids) => void deck.cancel(ids),
    remove: (ids, deleteFile) => {
      if (deleteFile) deleteIds = ids;
      else deck.remove(ids);
    },
  };

  // --- Keyboard ------------------------------------------------------------------------------

  async function pasteLink() {
    const text = await navigator.clipboard?.readText().catch(() => "");
    if (text && isAddable(text)) openAdd(text.trim());
  }

  // --- Links dropped on the window ---------------------------------------------------------------

  const LINK_TYPES = ["text/uri-list", "text/plain"] as const;

  function ondragover(e: DragEvent) {
    const types = e.dataTransfer?.types ?? [];
    if (openDialogs() > 0 || !LINK_TYPES.some((type) => types.includes(type))) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
  }

  function ondrop(e: DragEvent) {
    // The page of a dropped file must never replace the window.
    e.preventDefault();
    if (openDialogs() > 0) return;
    const text = LINK_TYPES.map((type) => e.dataTransfer?.getData(type)).find(Boolean) ?? "";
    // In a list of links, lines with "#" are comments.
    const links = text.split(/\r?\n/).filter((line) => line.trim() && !line.startsWith("#"));
    if (isAddable(links.join("\n"))) openAdd(links.join("\n"));
    else notices.show("Only links can be dropped here.");
  }

  const SHORTCUT_ACTIONS: Record<ShortcutId, () => unknown> = {
    help: () => (shortcutsOpen = true),
    add: () => openAdd(),
    paste: pasteLink,
    search: () => searchInput?.focus(),
    palette: () => (paletteOpen = !paletteOpen),
    inspector: toggleInspector,
    sidebar: () => prefs.update({ sidebarCollapsed: !prefs.sidebarCollapsed }),
    settings: () => (settingsAt = "general"),
    "pause-all": () => deck.pauseAll(),
    "resume-all": () => deck.resumeAll(),
  };
  /** These work while a dialog is open, too. */
  const ALWAYS: readonly ShortcutId[] = ["palette", "pause-all", "resume-all"];

  function onkeydown(e: KeyboardEvent) {
    if (e.key === "Escape") notices.dismissAll();
    const id = shortcutOf(e);
    if (!id) return;
    if (id !== "paste") e.preventDefault();
    if (openDialogs() === 0 || ALWAYS.includes(id)) void SHORTCUT_ACTIONS[id]();
  }

  const commands = $derived(
    paletteCommands({
      deck,
      prefs,
      notices,
      openAdd: () => openAdd(),
      openSettings: (at) => (settingsAt = at),
      openShortcuts: () => (shortcutsOpen = true),
      toggleBasket,
      toggleInspector,
    }),
  );

  /** Until the first steps are done or dismissed, the main window looks for a working browser. */
  async function checkBrowsers() {
    if (prefs.firstRunDismissed || setup?.done) return;
    try {
      setup = setupHint(await api.nativeHostStatus());
    } catch {
      // The settings say why, when somebody opens them.
    }
  }

  // --- Daemon --------------------------------------------------------------------------------

  async function start() {
    try {
      const [connection, portableStatus, stored, pending] = await Promise.all([
        api.getConnectionState(),
        api.getPortableStatus(),
        api.getUiPreferences(),
        api.takePendingUrls(),
      ]);
      deck.connection = connection;
      portable = portableStatus;
      prefs.load(stored);
      void checkBrowsers();
      void api.getDiskSpace?.().then((d) => (diskSpace = d)).catch(() => {});
      if (pending[0]) openAdd(pending[0]);
      if (connection.state === "connected") await deck.refresh();
    } catch {
      // Shown outside of Tauri, or the daemon is not ready yet; an event follows.
    }
    return Promise.all([
      api.onConnectionState((state) => {
        deck.connection = state;
        if (state.state === "connected") void deck.refresh();
      }),
      api.onSilentModeChanged((silent) => (prefs.silentMode = silent)),
      api.onAskWhereToSaveChanged((ask) => (prefs.askWhereToSave = ask)),
      api.onExternalUrls((urls) => {
        if (urls[0]) openAdd(urls[0]);
      }),
      api.onPowerCountdown((payload) => {
        powerCountdown = payload;
        powerAction = "none";
      }),
      api.onClipboardUrl(({ url }) => {
        clipboardUrl = url;
        clipboardHistory = [url, ...clipboardHistory.filter((u) => u !== url)].slice(0, 5);
      }),
      api.onProgress((payload) => deck.progress(payload)),
      api.onSegments((payload) => inspector.receiveSegments(payload)),
      api.onDownloadEvent((event) => {
        deck.event(event);
        if (event.type === "completed") {
          const p = loadUxPrefs();
          playCompletionChime({ enabled: p.completionSound, quietHours: p.quietHours });
          void api.getDiskSpace?.().then((d) => (diskSpace = d)).catch(() => {});
        }
      }),
      api.onResync((payload) => deck.resync(payload)),
    ]);
  }

  onMount(() => {
    const listeners = start().catch(() => []);
    const poll = setInterval(() => {
      if (deck.connection.state === "connected" && document.visibilityState === "visible") {
        void deck.loadStats();
        void api.getDiskSpace?.().then((d) => (diskSpace = d)).catch(() => {});
      }
      // The extension can start to work while this window is in view but has no new focus.
      if (setup?.action && document.visibilityState === "visible") void checkBrowsers();
    }, STATS_POLL_MS);
    return () => {
      clearInterval(poll);
      deck.destroy();
      inspector.destroy();
      notices.dismissAll();
      void listeners.then((all) => all.forEach((unlisten) => unlisten()));
    };
  });
</script>

<svelte:window {onkeydown} {ondragover} {ondrop} onresize={() => (viewportWidth = window.innerWidth)} onfocus={() => void checkBrowsers()} />

<div class="shell">
  <Sidebar
    {deck}
    {prefs}
    portable={isPortable ? portable : null}
    onRetry={() => void retryConnection()}
    onOpenSettings={() => (settingsAt = "general")}
  />

  <div class="content">
    <Toolbar
      {deck}
      {prefs}
      {actions}
      bind:searchInput
      onAdd={() => openAdd()}
      onOpenPalette={() => (paletteOpen = true)}
      onToggleBasket={() => void toggleBasket()}
    />

    {#if deck.connection.state === "disconnected"}
      <div class="banner" role="alert">
        <span>Downloads are not running. {deck.connection.reason}</span>
        <button type="button" class="btn small" onclick={() => void retryConnection()}>
          Retry
        </button>
      </div>
    {/if}

    {#if !deck.isEmpty && !prefs.firstRunDismissed && setup?.action}
      <section class="banner setup" aria-label="First steps">
        <Icon name="globe" size={16} />
        <span>{setup.text}</span>
        <button type="button" class="btn small" onclick={() => (settingsAt = "extension")}>
          {setup.action}
        </button>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Dismiss first steps"
          onclick={() => prefs.update({ firstRunDismissed: true })}
        >
          <Icon name="close" size={16} />
        </button>
      </section>
    {/if}

    {#if !deck.isEmpty}
      <div class="quick-bar" role="toolbar" aria-label="Quick filters">
        {#each ["Video", "Archives", "Software", "Documents", "Audio"] as cat (cat)}
          <button
            type="button"
            class="q-chip"
            aria-pressed={deck.categories.has(cat)}
            onclick={(e) => deck.toggleCategory(cat, e.ctrlKey || e.metaKey)}
          >
            {cat}
          </button>
        {/each}
        <button
          type="button"
          class="q-chip"
          aria-pressed={filterToday}
          onclick={() => (filterToday = !filterToday)}
        >
          Today
        </button>
        <button
          type="button"
          class="q-chip"
          aria-pressed={filterLarge}
          onclick={() => (filterLarge = !filterLarge)}
        >
          Large &gt; 100 MB
        </button>
        {#if clipboardHistory.length > 0}
          <div class="clip-tray">
            <button
              type="button"
              class="q-chip"
              aria-expanded={clipMenuOpen}
              onclick={() => (clipMenuOpen = !clipMenuOpen)}
            >
              <Icon name="link" size={12} />
              <span>Copied ({clipboardHistory.length})</span>
            </button>
            {#if clipMenuOpen}
              <div class="clip-menu" role="menu" aria-label="Recently copied links">
                {#each clipboardHistory as url (url)}
                  <button
                    type="button"
                    class="clip-opt ellipsis"
                    title={url}
                    onclick={() => {
                      clipMenuOpen = false;
                      openAdd(url);
                    }}
                  >
                    {url}
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        {/if}
      </div>
    {/if}

    <main class:dock-right={drawerShown && dock === "right"}>
      {#if deck.isEmpty}
        <EmptyDeck
          firstRun={!prefs.firstRunDismissed}
          {setup}
          onAdd={() => openAdd()}
          onConnectBrowser={() => (settingsAt = "extension")}
          onChooseFolder={() => void chooseDefaultFolder()}
          onSetupMedia={() => (settingsAt = "security")}
          onDismiss={() => prefs.update({ firstRunDismissed: true })}
        />
      {:else}
        <DownloadTable
          rowOrder={visibleRowOrder}
          rowMap={deck.rowMap}
          totalCount={filterToday || filterLarge ? visibleRowOrder.length : deck.total}
          rowHeight={prefs.density === "compact" ? 36 : 42}
          bottomPaddingPx={coveredPx}
          columns={prefs.columns}
          sort={prefs.sort}
          selection={deck.selection}
          focusedIndex={deck.focusedIndex}
          {emptyMessage}
          onSelectionChange={(next) => (deck.selection = next)}
          onFocusIndexChange={(index) => (deck.focusedIndex = index)}
          onSortChange={(sort) => deck.setSort(sort)}
          onColumnsChange={(columns) => prefs.update({ columns })}
          onNeedMore={() => void deck.loadMore()}
          onVisibleRangeChange={(start, end, rows) => deck.visibleRange(start, end, rows)}
          {actions}
        />
      {/if}

      <InspectorHost
        {deck}
        {inspector}
        {prefs}
        {notices}
        {dock}
        {actions}
        onClose={() => showInspector(null)}
        onOpenSettings={(at) => (settingsAt = at)}
      />

      <ToastStack
        {deck}
        {notices}
        {clipboardUrl}
        offsetPx={coveredPx}
        onAddClipboardUrl={() => {
          openAdd(clipboardUrl ?? "");
          clipboardUrl = null;
        }}
        onDismissClipboardUrl={() => (clipboardUrl = null)}
      />
    </main>

    <StatusBar
      stats={deck.stats}
      portable={isPortable}
      {diskSpace}
      {powerAction}
      onPowerAction={setPowerAction}
      onSetSpeedLimit={(bps) => void setSpeedLimit(bps)}
    />
  </div>
</div>

<div class="sr-only" aria-live="polite">{notices.announcement}</div>

{#if addText !== null}
  <AddUrlDialog
    initialText={addText}
    onClose={() => (addText = null)}
    onAdded={(added) => void deck.added(added)}
  />
{/if}

<RefreshDialog
  open={refreshRow !== null}
  row={refreshRow}
  onClose={() => (refreshRow = null)}
  onRefresh={(id, newUrl, referrerUrl) =>
    reloadAfter(id, api.refreshDownload({ id, newUrl, ...(referrerUrl && { referrerUrl }) }))}
  onRestartFromZero={(id) => deck.restartFromZero(id)}
/>

{#if handoffRows.length > 0}
  <HandoffDialog
    rows={handoffRows}
    onClose={() => (handoffRows = [])}
    onDone={handedOff}
    onManageRemotes={() => {
      handoffRows = [];
      settingsAt = "remotes";
    }}
  />
{/if}

<RelinkDialog
  open={relinkRow !== null}
  row={relinkRow}
  onClose={() => (relinkRow = null)}
  onPickFile={async () => (await api.pickFile()).path}
  onRelink={(id, newPath, verifyBlake3) =>
    reloadAfter(id, api.relinkDownload({ id, newPath, verifyBlake3 }))}
/>

{#if settingsAt !== null}
  <SettingsModal
    target={settingsAt}
    {prefs}
    {portable}
    {powerAction}
    onPowerAction={setPowerAction}
    onChanged={() => void deck.loadStats()}
    onOpenShortcuts={() => (shortcutsOpen = true)}
    onClose={() => {
      settingsAt = null;
      void checkBrowsers();
    }}
  />
{/if}

{#if deleteIds}
  {@const ids = deleteIds}
  <DeleteFilesDialog
    count={ids.length}
    onCancel={() => (deleteIds = null)}
    onConfirm={() => {
      void deck.deleteFiles(ids);
      deleteIds = null;
    }}
  />
{/if}

{#if shortcutsOpen}
  <ShortcutSheetModal onClose={() => (shortcutsOpen = false)} />
{/if}

<CommandPalette
  open={paletteOpen}
  {commands}
  recentCommandIds={prefs.recentCommands}
  onClose={() => (paletteOpen = false)}
  onExecuteCommand={(id) =>
    prefs.update({
      recentCommands: [id, ...prefs.recentCommands.filter((c) => c !== id)].slice(0, 10),
    })}
  onQuickAdd={(url, startPaused) => deck.add({ url, startPaused })}
  onSearchHistory={(query) => api.searchHistory({ query, limit: 25, offset: 0 })}
  onSelectRow={inspect}
/>

<PowerCountdownModal
  payload={powerCountdown}
  onCancel={() => {
    powerCountdown = null;
    setPowerAction("none");
    notices.show("Scheduled power action cancelled.");
  }}
  onExecute={(action) => {
    powerCountdown = null;
    void notices.attempt(api.triggerPowerActionNow(action), "Power action failed.");
  }}
/>

<style>
  .shell {
    display: flex;
    width: 100%;
    height: 100%;
    background: var(--bg-app);
  }
  .content {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  main {
    position: relative;
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
  }
  main.dock-right {
    flex-direction: row;
  }
  .banner {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: 6px var(--sp-3);
    border-bottom: var(--hairline) solid var(--status-danger);
    background: var(--bg-subtle);
    color: var(--status-danger);
    font-size: var(--fs-sm);
  }
  .setup {
    border-bottom-color: var(--line-hairline);
    color: var(--text-primary);
  }
  .setup span {
    flex: 1;
  }
  .quick-bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
    flex-wrap: wrap;
  }
  .q-chip {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    padding: 0 10px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-pill);
    background: var(--bg-surface);
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
    transition:
      background-color var(--t-fast) ease,
      border-color var(--t-fast) ease,
      color var(--t-fast) ease;
  }
  .q-chip:hover {
    background: var(--bg-hover);
    border-color: var(--line-control);
    color: var(--text-primary);
  }
  .q-chip[aria-pressed="true"] {
    border-color: var(--accent);
    background: var(--bg-selected);
    color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .clip-tray {
    position: relative;
    margin-left: auto;
  }
  .clip-menu {
    position: absolute;
    right: 0;
    top: calc(100% + 6px);
    z-index: 30;
    width: 300px;
    padding: 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .clip-opt {
    padding: 6px 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    text-align: left;
    cursor: pointer;
  }
  .clip-opt:hover {
    background: var(--bg-hover);
  }
</style>
