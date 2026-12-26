<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Icon from "./lib/brand/Icon.svelte";
  import AddUrlDialog from "./lib/components/dialogs/AddUrlDialog.svelte";
  import ConvertDialog from "./lib/components/dialogs/ConvertDialog.svelte";
  import CommandPalette from "./lib/components/shell/CommandPalette.svelte";
  import DeleteFilesDialog from "./lib/components/dialogs/DeleteFilesDialog.svelte";
  import DownloadTable from "./lib/components/list/DownloadTable.svelte";
  import EmptyDeck from "./lib/components/shell/EmptyDeck.svelte";
  import ExtractDialog from "./lib/components/dialogs/ExtractDialog.svelte";
  import HandoffDialog from "./lib/components/dialogs/HandoffDialog.svelte";
  import DetailsHost from "./lib/components/details/DetailsHost.svelte";
  import PowerCountdownModal from "./lib/components/dialogs/PowerCountdownModal.svelte";
  import QueueDialog from "./lib/components/dialogs/QueueDialog.svelte";
  import RefreshDialog from "./lib/components/dialogs/RefreshDialog.svelte";
  import RelinkDialog from "./lib/components/dialogs/RelinkDialog.svelte";
  import ChangeDialog from "./lib/components/dialogs/ChangeDialog.svelte";
  import SignInDialog from "./lib/components/dialogs/SignInDialog.svelte";
  import SettingsModal from "./lib/components/settings/SettingsModal.svelte";
  import ShortcutSheetModal from "./lib/components/dialogs/ShortcutSheetModal.svelte";
  import StartScreen from "./lib/components/dialogs/StartScreen.svelte";
  import Sidebar from "./lib/components/shell/Sidebar.svelte";
  import DeckBar from "./lib/components/shell/DeckBar.svelte";
  import ToastStack from "./lib/components/shell/ToastStack.svelte";
  import TopBar from "./lib/components/shell/TopBar.svelte";
  import ViewBar from "./lib/components/list/ViewBar.svelte";
  import { Deck } from "./lib/deck.svelte";
  import { BrowserLinks } from "./lib/browserLinks.svelte";
  import { playCompletionChime } from "./lib/chime";
  import { openDialogs } from "./lib/focusTrap";
  import { formatSpeed, formatStateLabel } from "./lib/format";
  import { Helpers, usable } from "./lib/helpers.svelte";
  import { Inspector } from "./lib/inspector.svelte";
  import { messageOf } from "./lib/errors";
  import { api } from "./lib/ipc";
  import { NewVersion } from "./lib/newVersion.svelte";
  import { Notices } from "./lib/notices.svelte";
  import { paletteCommands } from "./lib/paletteCommands";
  import { Preferences } from "./lib/preferences.svelte";
  import type { RowActions } from "./lib/rowActions";
  import { loadSoundPrefs } from "./lib/soundPrefs";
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
  /** From here on, the details have room beside the list. Below the other, they never have. */
  const WIDE_WINDOW_PX = 1180;
  const NARROW_WINDOW_PX = 960;
  /** `--row-h` for each density (tokens.css). */
  const ROW_PX = { default: 46, compact: 34 } as const;
  const MAX_COPIED_LINKS = 5;

  const prefs = new Preferences();
  const notices = new Notices(prefs);
  const deck = new Deck(prefs, notices);
  const inspector = new Inspector();
  const links = new BrowserLinks();
  const helpers = new Helpers(prefs);
  const newVersion = new NewVersion();
  deck.onChanged = (id) => void inspector.reload(id);
  deck.onExtract = (row) => (extractRows = [row]);

  let portable = $state<PortableStatus | null>(null);
  let diskSpace = $state<DiskSpaceView | null>(null);
  let powerAction = $state<SessionPowerAction>("none");
  let powerCountdown = $state<PowerCountdownPayload | null>(null);
  let clipboardUrl = $state<string | null>(null);
  let copiedLinks = $state.raw<string[]>([]);
  let searchInput = $state<HTMLInputElement | null>(null);
  let viewportWidth = $state(window.innerWidth);

  // Open dialogs. A value is what the dialog is about.
  let addText = $state<string | null>(null);
  let settingsAt = $state<SettingsTarget | null>(null);
  let refreshRow = $state<DownloadRow | null>(null);
  let relinkRow = $state<DownloadRow | null>(null);
  let handoffRows = $state.raw<DownloadRow[]>([]);
  let extractRows = $state.raw<DownloadRow[]>([]);
  let convertRow = $state.raw<DownloadRow | null>(null);
  let queueRows = $state.raw<DownloadRow[]>([]);
  let changing = $state.raw<{ rows: DownloadRow[]; share: boolean } | null>(null);
  let signInRows = $state.raw<DownloadRow[]>([]);
  let deletion = $state.raw<{ ids: string[]; forGood: boolean } | null>(null);
  let paletteOpen = $state(false);
  let shortcutsOpen = $state(false);
  let startOpen = $state(false);

  const setup = $derived(links.setup);
  const isPortable = $derived(
    portable?.portable === true ||
      (deck.connection.state === "connected" && deck.connection.portable === true),
  );
  /** Between the two widths, the user chooses the side. */
  const dockIsFree = $derived(
    viewportWidth >= NARROW_WINDOW_PX && viewportWidth < WIDE_WINDOW_PX,
  );
  const dock = $derived.by(() => {
    if (dockIsFree) return prefs.drawerDock;
    return viewportWidth >= WIDE_WINDOW_PX ? "right" : "bottom";
  });
  /** The open details stay when a filter or a search leaves their download out of the list. */
  const drawerShown = $derived(
    prefs.drawerOpen &&
      inspector.id !== null &&
      (deck.rowMap.has(inspector.id) || inspector.detail !== null),
  );
  const coveredPx = $derived(drawerShown && dock === "bottom" ? prefs.drawerHeight : 0);
  const emptyMessage = $derived.by(() => {
    if (deck.searching) return `No downloads match “${deck.search.trim()}”`;
    if (!deck.loaded) return "Waiting for the download service…";
    return deck.addedSince !== "any" || deck.minBytes > 0
      ? "No downloads match these filters."
      : "Nothing here.";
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

  function lookAt(id: string | null) {
    deck.pinnedId = id;
    inspector.show(id);
  }

  /** The details of a removed download close. The next selected one opens them again. */
  function forget(ids: readonly string[]) {
    if (inspector.id && ids.includes(inspector.id)) lookAt(null);
  }

  /** Asks once more about those that no recycle bin can take. */
  async function deleteFiles(ids: string[], forGood: boolean) {
    deletion = null;
    const left = await deck.deleteFiles(ids, forGood);
    forget(ids.filter((id) => !left.includes(id)));
    if (left.length > 0) deletion = { ids: left, forGood: true };
  }

  function showDetails(id: string | null) {
    prefs.update({ drawerOpen: id !== null });
    lookAt(id);
  }

  // The open panel follows the one download that is selected.
  $effect(() => {
    const { ids, allMatching } = deck.selection;
    if (!prefs.drawerOpen || allMatching || ids.size !== 1) return;
    const [id] = ids;
    untrack(() => {
      if (id && id !== inspector.id) lookAt(id);
    });
  });

  function inspect(row: DownloadRow) {
    const index = deck.cache.indexOf(row.id);
    if (index >= 0) {
      deck.focusedIndex = index;
      deck.selection = selectSingle(row.id, index);
    }
    showDetails(row.id);
    notices.announce(
      `Details of ${row.filename}, ${formatStateLabel(row.state, row.pauseReason, row.errorCode)}`,
    );
  }

  function toggleDetails() {
    const id = drawerShown ? null : deck.targets()[0];
    if (id !== undefined) showDetails(id);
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
        maxBps === null ? "Speed limit removed." : `Speed limit set to ${formatSpeed(maxBps)}.`,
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
    again: (ids) => void deck.again(ids),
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
    extract: (rows) => (extractRows = rows),
    stopWork: (rows) => void deck.stopWork(rows),
    convert: (row) => (convertRow = row),
    moveToQueue: (rows) => (queueRows = rows),
    arrange: (ids, place) => void deck.arrange(ids, place),
    limit: (rows) => (changing = { rows, share: false }),
    share: (rows) => (changing = { rows, share: true }),
    stopSharing: (rows) => void deck.stopSharing(rows),
    signIn: (rows) => (signInRows = rows),
    copyUrls: (rows) =>
      void notices.copy(
        rows.map((r) => r.url).join("\n"),
        rows.length === 1 ? "Copied URL" : `Copied ${rows.length} URLs`,
      ),
    cancel: (ids) => void deck.cancel(ids),
    remove: (ids, deleteFile) => {
      if (deleteFile) deletion = { ids, forGood: false };
      else {
        deck.remove(ids);
        forget(ids);
      }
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
    inspector: toggleDetails,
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
      openAdd: () => openAdd(),
      openSettings: (at) => (settingsAt = at),
      openShortcuts: () => (shortcutsOpen = true),
      openStart: () => (startOpen = true),
      setSpeedLimit,
      toggleBasket,
      toggleDetails,
    }),
  );

  async function connected() {
    void readDiskSpace();
    void checkHelpers();
    void deck.loadSettings();
    await deck.refresh();
  }

  async function readDiskSpace() {
    try {
      diskSpace = await api.getDiskSpace();
    } catch {
      // Not every file system tells. Then the deck does not show it.
    }
  }

  /** Where a browser cannot be asked, the settings say why. */
  const checkBrowsers = () => links.load().catch(() => {});

  /** Loads the helpers that the user ticked in the installer. */
  async function checkHelpers() {
    try {
      await helpers.load();
    } catch {
      return;
    }
    if (prefs.helpersWanted.length > 0) void setUpHelpers(helpers.finish());
  }

  async function setUpHelpers(work: Promise<string>) {
    const done = await notices.attempt(work, "The helpers could not be set up.");
    if (done) notices.show(done, "ok");
  }

  // --- Daemon --------------------------------------------------------------------------------

  async function start() {
    // Before the state is read: a change between the question and the first event would be lost.
    let told = false;
    let ready = false;
    const listeners = await Promise.all([
      api.onConnectionState((state) => {
        told = true;
        deck.connection = state;
        if (ready && state.state === "connected") void connected();
      }),
      api.onSilentModeChanged((silent) => (prefs.silentMode = silent)),
      api.onAskWhereToSaveChanged((ask) => (prefs.askWhereToSave = ask)),
      api.onShowProgressChanged((show) => (prefs.showProgress = show)),
      api.onExternalUrls((urls) => {
        if (urls[0]) openAdd(urls[0]);
      }),
      api.onPowerCountdown((payload) => {
        powerCountdown = payload;
        powerAction = "none";
      }),
      api.onClipboardUrl(({ url }) => {
        clipboardUrl = url;
        copiedLinks = [url, ...copiedLinks.filter((u) => u !== url)].slice(0, MAX_COPIED_LINKS);
      }),
      api.onProgress((payload) => deck.progress(payload)),
      api.onSegments((payload) => inspector.receiveSegments(payload)),
      api.onDownloadEvent((event) => {
        deck.event(event);
        if (event.type === "removed") forget([event.id]);
        if (event.type === "completed") {
          const { completionSound, quietHours } = loadSoundPrefs();
          playCompletionChime({ enabled: completionSound, quietHours });
          void readDiskSpace();
        }
      }),
      api.onResync((payload) => deck.resync(payload)),
    ]);
    try {
      const [connection, portableStatus, stored, pending] = await Promise.all([
        api.getConnectionState(),
        api.getPortableStatus(),
        api.getUiPreferences(),
        api.takePendingUrls(),
      ]);
      if (!told) deck.connection = connection;
      portable = portableStatus;
      prefs.load(stored);
      void checkBrowsers();
      if (pending[0]) openAdd(pending[0]);
      else startOpen = !prefs.welcomeSeen;
    } catch {
      // What the shell does not tell stays as it is.
    }
    // Not earlier: this needs the preferences.
    ready = true;
    if (deck.connection.state === "connected") void connected();
    return listeners;
  }

  onMount(() => {
    const listeners = start().catch(() => []);
    const poll = setInterval(() => {
      if (deck.connection.state === "connected" && document.visibilityState === "visible") {
        void deck.loadStats();
        void readDiskSpace();
        void newVersion.lookIfDue().catch(() => {});
      }
      // The extension can start to work while this window is in view but has no new focus.
      if (document.visibilityState === "visible") void checkBrowsers();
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
  <div class="window">
    <Sidebar {deck} {prefs} onOpenSettings={() => (settingsAt = "general")} />

    <div class="content">
      <TopBar
        {deck}
        {copiedLinks}
        bind:searchInput
        onAdd={openAdd}
        onOpenPalette={() => (paletteOpen = true)}
      />

      <div class="sheet">
        {#if deck.connection.state === "disconnected"}
          <div class="banner err" role="alert">
            <Icon name="alert" size={16} />
            <span>Downloads are not running. {deck.connection.reason}</span>
            <button type="button" class="btn small" onclick={() => void retryConnection()}>
              Retry
            </button>
          </div>
        {/if}

        {#if !deck.isEmpty && !prefs.firstRunDismissed && setup?.action}
          <section class="banner" aria-label="First steps">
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

        {#if newVersion.shown}
          {@const version = newVersion.shown}
          <section class="banner" aria-label="New version">
            <Icon name="refresh" size={16} />
            <span>Downdeck {version} is available.</span>
            <button
              type="button"
              class="btn small"
              onclick={() =>
                void notices.attempt(api.openReleasePage(version), "The page could not be opened.")}
            >
              What is new
            </button>
            <button type="button" class="btn ghost small" onclick={() => newVersion.skip()}>
              Skip this version
            </button>
          </section>
        {/if}

        <main class:dock-right={drawerShown && dock === "right"}>
          {#if deck.isEmpty}
            <EmptyDeck
              firstRun={!prefs.firstRunDismissed}
              {setup}
              helpersReady={helpers.parts.length > 0 && helpers.missing.length === 0}
              onAdd={() => openAdd()}
              onConnectBrowser={() => (settingsAt = "extension")}
              onChooseFolder={() => void chooseDefaultFolder()}
              onSetupMedia={() => (settingsAt = "media-tools")}
              onDismiss={() => prefs.update({ firstRunDismissed: true })}
            />
          {:else}
            <div class="list">
              <ViewBar {deck} {actions} detailsOpen={drawerShown} onToggleDetails={toggleDetails} />
              <DownloadTable
                rowOrder={deck.rowOrder}
                rowMap={deck.rowMap}
                totalCount={deck.total}
                rowHeight={ROW_PX[prefs.density]}
                bottomPaddingPx={coveredPx}
                columns={prefs.columns}
                sort={deck.sort}
                canArrange={deck.canArrange}
                selection={deck.selection}
                focusedIndex={deck.focusedIndex}
                {emptyMessage}
                work={deck}
                onSelectionChange={(next) => (deck.selection = next)}
                onFocusIndexChange={(index) => (deck.focusedIndex = index)}
                onSortChange={(sort) => deck.setSort(sort)}
                onColumnsChange={(columns) => prefs.update({ columns })}
                onNeedMore={() => void deck.loadMore()}
                onVisibleRangeChange={(start, end, rows) => deck.visibleRange(start, end, rows)}
                {actions}
              />
            </div>
          {/if}

          <DetailsHost
            {deck}
            {inspector}
            {prefs}
            {notices}
            {dock}
            {dockIsFree}
            {actions}
            open={drawerShown}
            onClose={() => showDetails(null)}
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
      </div>
    </div>
  </div>

  <DeckBar
    {deck}
    portable={isPortable}
    {diskSpace}
    {links}
    {helpers}
    {powerAction}
    onPowerAction={setPowerAction}
    onSetSpeedLimit={(bps) => void setSpeedLimit(bps)}
    onOpenLimits={() => (settingsAt = "limit")}
    onOpenSettings={(at) => (settingsAt = at)}
  />
</div>

<div class="sr-only" aria-live="polite">{notices.announcement}</div>

{#if addText !== null}
  <AddUrlDialog
    initialText={addText}
    queues={deck.queues}
    autoExtract={deck.autoExtract}
    hasVideoHelper={helpers.rows.length === 0 || usable(helpers.row("yt-dlp"))}
    onGetHelper={() => {
      addText = null;
      settingsAt = "media-tools";
    }}
    onClose={() => (addText = null)}
    onAdded={(added) => void deck.added(added)}
    onProblem={(message) => notices.show(message, "err")}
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

{#if extractRows.length > 0}
  <ExtractDialog
    rows={extractRows}
    {helpers}
    onStarted={(ids) => deck.workStarted(ids)}
    onClose={() => (extractRows = [])}
  />
{/if}

{#if convertRow}
  <ConvertDialog
    row={convertRow}
    {helpers}
    onStarted={(ids) => deck.workStarted(ids)}
    onGetHelper={() => {
      convertRow = null;
      settingsAt = "media-tools";
    }}
    onClose={() => (convertRow = null)}
  />
{/if}

{#if queueRows.length > 0}
  <QueueDialog
    rows={queueRows}
    queues={deck.queues}
    onMoved={() => void deck.refresh()}
    onClose={() => (queueRows = [])}
  />
{/if}

{#if changing}
  <ChangeDialog
    {...changing}
    onSaved={() => void deck.load(true)}
    onClose={() => (changing = null)}
  />
{/if}

{#if signInRows.length > 0}
  <SignInDialog
    rows={signInRows}
    onSignedIn={(ids) => void deck.resume(ids)}
    onClose={() => (signInRows = [])}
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
    {links}
    {helpers}
    {newVersion}
    {portable}
    {powerAction}
    onPowerAction={setPowerAction}
    onChanged={() => void deck.loadStats()}
    onOpenShortcuts={() => (shortcutsOpen = true)}
    onClose={() => {
      settingsAt = null;
      void deck.loadSettings();
      void checkBrowsers();
    }}
  />
{/if}

{#if startOpen}
  <StartScreen
    {links}
    {helpers}
    onSetUp={(names) => void setUpHelpers(helpers.setUp(names))}
    onClose={() => {
      startOpen = false;
      prefs.update({ welcomeSeen: true });
    }}
  />
{/if}

{#if deletion}
  {@const { ids, forGood } = deletion}
  <DeleteFilesDialog
    count={ids.length}
    {forGood}
    onCancel={() => (deletion = null)}
    onConfirm={() => void deleteFiles(ids, forGood)}
  />
{/if}

{#if shortcutsOpen}
  <ShortcutSheetModal onClose={() => (shortcutsOpen = false)} />
{/if}

{#if paletteOpen}
  <CommandPalette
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
{/if}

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
    flex-direction: column;
    width: 100%;
    height: 100%;
    background: var(--bg-app);
  }
  .window {
    display: flex;
    flex: 1;
    min-height: 0;
  }
  .content {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  /* The list lies on the window like a sheet: the lines are at its top and its left side only. */
  .sheet {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    border: solid var(--line-hairline);
    border-width: var(--hairline) 0 0 var(--hairline);
    border-top-left-radius: var(--radius-lg);
    background: var(--bg-surface);
    overflow: hidden;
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
  .list {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    min-height: 0;
  }
  .banner {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 7px var(--sp-3) 7px var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
  }
  .banner span {
    flex: 1;
  }
  .banner > :global(.icon) {
    color: var(--accent);
  }
  .banner.err {
    background: var(--status-danger-bg);
    color: var(--status-danger);
  }
  .banner.err > :global(.icon) {
    color: inherit;
  }
</style>
