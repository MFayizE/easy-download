<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { browser } from "wxt/browser";
  import { isValidCaptureKey, type CapturePayload } from "../../src/lib/collector";
  import {
    dedupLinks,
    detectPaginationLinks,
    expandSequence,
    filterLinksSlice,
    groupIntoPackages,
    LINKGRABBER_PAGE_SIZE,
    parseExtensionList,
    type BatchSendSummary,
    type GrabberItem,
    type LinkPreset,
    type PackageGroupMode,
  } from "../../src/lib/linkgrabber";

  const PRESETS: Array<{ id: LinkPreset; label: string }> = [
    { id: "all", label: "All" },
    { id: "archives", label: "Archives" },
    { id: "programs", label: "Programs" },
    { id: "documents", label: "Documents" },
    { id: "media", label: "Media" },
    { id: "images", label: "Images" },
  ];

  let pageTitle = $state("");
  let pageUrl = $state("");
  let sourceTabId = $state<number | undefined>(undefined);
  let sourceCookieStoreId = $state<string | undefined>(undefined);
  let truncated = $state(false);
  let allItems = $state<GrabberItem[]>([]);
  let filteredItems = $state<GrabberItem[]>([]);
  const selectedIds = new SvelteSet<string>();

  let preset = $state<LinkPreset>("all");
  let search = $state("");
  let includeExtsText = $state("");
  let excludeExtsText = $state("");
  let regexPattern = $state("");
  let regexError = $state("");
  let regexAborted = $state(false);
  let filterElapsedMs = $state(0);

  let pageIndex = $state(0);
  let groupMode = $state<PackageGroupMode>("none");
  let groupRegex = $state("");
  const collapsedPackages = new SvelteSet<string>();
  let seqInput = $state("");
  let seqError = $state("");

  let includeCookies = $state(false);
  let startPaused = $state(false);
  let sending = $state(false);
  let sendDone = $state(0);
  let sendTotal = $state(0);
  let summary = $state<BatchSendSummary | null>(null);
  let liveNotice = $state("");
  let filterToken = 0;

  const totalPages = $derived(Math.max(1, Math.ceil(filteredItems.length / LINKGRABBER_PAGE_SIZE)));
  const pageItems = $derived(
    filteredItems.slice(
      pageIndex * LINKGRABBER_PAGE_SIZE,
      (pageIndex + 1) * LINKGRABBER_PAGE_SIZE,
    ),
  );
  const packages = $derived(groupIntoPackages(filteredItems, groupMode, groupRegex));
  const paginationLinks = $derived(detectPaginationLinks(allItems, pageUrl));
  const selectedCount = $derived(selectedIds.size);

  function togglePackageCollapse(key: string): void {
    if (collapsedPackages.has(key)) collapsedPackages.delete(key);
    else collapsedPackages.add(key);
  }

  function selectPackage(items: GrabberItem[], selected: boolean): void {
    for (const item of items) {
      if (selected) selectedIds.add(item.id);
      else selectedIds.delete(item.id);
    }
    liveNotice = `Selected ${selectedIds.size} links.`;
  }

  function openPaginationTab(url: string): void {
    void browser.tabs?.create?.({ url }).catch(() => {});
  }

  async function applyFilter(): Promise<void> {
    const token = ++filterToken;
    regexError = "";
    regexAborted = false;
    const result = await filterLinksSlice(allItems, {
      preset,
      search,
      includeExts: parseExtensionList(includeExtsText),
      excludeExts: parseExtensionList(excludeExtsText),
      regexPattern,
    });
    if (token !== filterToken) return;
    filterElapsedMs = Math.round(result.elapsedMs * 10) / 10;
    if (result.invalidRegex) {
      regexError = "Invalid regular expression.";
      filteredItems = [];
    } else {
      filteredItems = result.items;
      regexAborted = result.aborted;
    }
    if (result.truncatedPattern) {
      regexError = "Regex pattern was capped at 256 characters.";
    }
    pageIndex = 0;
  }

  function toggleRow(id: string): void {
    if (selectedIds.has(id)) selectedIds.delete(id);
    else selectedIds.add(id);
  }

  function selectAllFiltered(): void {
    for (const item of filteredItems) selectedIds.add(item.id);
    liveNotice = `Selected ${selectedIds.size} links.`;
  }

  function invertFiltered(): void {
    for (const item of filteredItems) {
      if (selectedIds.has(item.id)) selectedIds.delete(item.id);
      else selectedIds.add(item.id);
    }
    liveNotice = `Selected ${selectedIds.size} links.`;
  }

  function clearSelection(): void {
    selectedIds.clear();
    liveNotice = "Selection cleared.";
  }

  function onAddSequence(): void {
    seqError = "";
    const res = expandSequence(seqInput);
    if (!res.ok) {
      seqError = res.error ?? "Invalid sequence.";
      return;
    }
    const existing = allItems.map((i) => ({ url: i.url, text: i.text, tag: i.tag }));
    const appended = res.urls.map((u) => ({ url: u, text: "", tag: "a" as const }));
    const merged = dedupLinks([...existing, ...appended]);
    allItems = merged;
    const addedSet = new Set(res.urls);
    for (const item of merged) {
      if (addedSet.has(item.url)) selectedIds.add(item.id);
    }
    seqInput = "";
    liveNotice = `Added ${res.urls.length} sequence URLs.`;
    void applyFilter();
  }

  async function onSendSelected(): Promise<void> {
    if (sending) return;
    const chosen = allItems.filter((i) => selectedIds.has(i.id));
    if (chosen.length === 0) {
      liveNotice = "Select at least one link first.";
      return;
    }
    let grantCookies = includeCookies;
    if (grantCookies) {
      try {
        grantCookies = await browser.permissions.request({
          permissions: ["cookies"],
          origins: ["<all_urls>"],
        });
      } catch {
        grantCookies = false;
      }
      if (!grantCookies) {
        liveNotice = "Cookie permission declined; sending without cookies.";
      }
    }
    sending = true;
    summary = null;
    sendDone = 0;
    sendTotal = chosen.length;
    try {
      const res = (await browser.runtime.sendMessage({
        type: "linkgrabber_send",
        items: chosen.map((c) => ({
          url: c.url,
          host: c.host,
          filename: c.filename,
          text: c.text,
        })),
        startPaused,
        withCreds: grantCookies,
        ...(typeof sourceTabId === "number" && sourceTabId >= 0 ? { sourceTabId } : {}),
        ...(sourceCookieStoreId ? { sourceCookieStoreId } : {}),
      })) as BatchSendSummary;
      if (res && typeof res === "object" && "accepted" in res) {
        summary = res;
        sendDone = res.total;
        liveNotice = `Sent ${res.accepted} of ${res.total} links to EASY DOWNLOAD.`;
      } else {
        liveNotice = "Unable to send batch to native host.";
      }
    } catch {
      liveNotice = "Batch send failed.";
    } finally {
      sending = false;
    }
  }

  onMount(() => {
    void (async () => {
      const rawHash = window.location.hash.replace(/^#/, "").trim();
      if (!isValidCaptureKey(rawHash)) {
        filteredItems = [];
        return;
      }
      try {
        const res = await browser.storage.session.get(rawHash);
        const payload = res[rawHash] as CapturePayload | undefined;
        // One-time hand-over: delete session key immediately after reading.
        await browser.storage.session.remove(rawHash).catch(() => {});
        if (payload && Array.isArray(payload.links)) {
          pageTitle = payload.pageTitle ?? "";
          pageUrl = payload.pageUrl ?? "";
          sourceTabId =
            typeof payload.sourceTabId === "number" && payload.sourceTabId >= 0
              ? payload.sourceTabId
              : undefined;
          sourceCookieStoreId =
            typeof payload.sourceCookieStoreId === "string" && payload.sourceCookieStoreId
              ? payload.sourceCookieStoreId
              : undefined;
          truncated = Boolean(payload.truncated);
          const deduped = dedupLinks(payload.links);
          allItems = deduped;
          await applyFilter();
        }
      } catch {
        liveNotice = "Could not load captured links.";
      }
    })();
  });
</script>

<main class="shell">
  <header class="header">
    <div>
      <h1>LinkGrabber</h1>
      <p class="subtitle">
        {#if pageTitle || pageUrl}
          {pageTitle || pageUrl} · {allItems.length} unique links
          {#if truncated}(capped at 5,000){/if}
        {:else}
          Capture links from a tab or generate a numeric sequence below.
        {/if}
      </p>
    </div>
    <div class="header-meta">
      <span class="badge mono">{filteredItems.length} shown · {filterElapsedMs} ms</span>
      <span class="badge badge-accent mono">{selectedCount} selected</span>
    </div>
  </header>

  <section class="toolbar" aria-label="Filters">
    <div class="preset-row" role="group" aria-label="File type presets">
      {#each PRESETS as p (p.id)}
        <button
          type="button"
          class="chip"
          class:active={preset === p.id}
          aria-pressed={preset === p.id}
          onclick={() => {
            preset = p.id;
            void applyFilter();
          }}
        >
          {p.label}
        </button>
      {/each}
    </div>

    <div class="filter-grid">
      <label class="field">
        <span>Search text</span>
        <input
          type="search"
          bind:value={search}
          placeholder="filename, host, or text"
          oninput={() => void applyFilter()}
        />
      </label>
      <label class="field">
        <span>Include extensions</span>
        <input
          type="text"
          bind:value={includeExtsText}
          placeholder="zip, iso, pdf"
          oninput={() => void applyFilter()}
        />
      </label>
      <label class="field">
        <span>Exclude extensions</span>
        <input
          type="text"
          bind:value={excludeExtsText}
          placeholder="html, svg"
          oninput={() => void applyFilter()}
        />
      </label>
      <label class="field">
        <span>Regex (max 256 chars)</span>
        <input
          type="text"
          maxlength="256"
          bind:value={regexPattern}
          placeholder="archive_\\d+\\.zip$"
          oninput={() => void applyFilter()}
        />
      </label>
    </div>

    {#if regexError}
      <p class="alert warn" role="alert">{regexError}</p>
    {/if}
    {#if regexAborted}
      <p class="alert warn" role="alert">
        Regex evaluation stopped at the 1.5 s safety cap; showing partial matches.
      </p>
    {/if}
  </section>

  <section class="toolbar seq-row" aria-label="Numeric sequence generator">
    <label class="field flex1">
      <span>Sequence pattern (max 5,000 URLs, scheme/host fixed)</span>
      <input
        type="text"
        bind:value={seqInput}
        placeholder="example.com/archive_[001-020].zip"
        onkeydown={(e) => {
          if (e.key === "Enter") onAddSequence();
        }}
      />
    </label>
    <button type="button" class="btn" onclick={onAddSequence}>Expand sequence</button>
    {#if seqError}
      <p class="alert danger" role="alert">{seqError}</p>
    {/if}
  </section>

  <section class="actions-bar">
    <div class="btn-group">
      <button type="button" class="btn" onclick={selectAllFiltered}>Select all shown</button>
      <button type="button" class="btn" onclick={invertFiltered}>Invert shown</button>
      <button type="button" class="btn" onclick={clearSelection}>Clear</button>
      <label class="group-picker">
        <span>Group:</span>
        <select bind:value={groupMode} aria-label="Package grouping">
          <option value="none">None</option>
          <option value="domain">Domain</option>
          <option value="preset">Type</option>
          <option value="regex">Regex</option>
        </select>
      </label>
      {#if groupMode === "regex"}
        <input
          type="text"
          class="group-regex"
          maxlength="256"
          bind:value={groupRegex}
          placeholder="^(season_\d+)"
          aria-label="Package group regex"
        />
      {/if}
    </div>
    <div class="btn-group">
      <label class="check">
        <input type="checkbox" bind:checked={includeCookies} />
        <span>Include login cookies</span>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={startPaused} />
        <span>Start paused</span>
      </label>
      <button
        type="button"
        class="btn btn-primary"
        disabled={sending || selectedCount === 0}
        onclick={() => void onSendSelected()}
      >
        {sending ? `Sending ${sendDone}/${sendTotal}…` : `Send selected (${selectedCount})`}
      </button>
    </div>
  </section>

  {#if summary}
    <section class="summary" role="status">
      <strong>Batch complete:</strong>
      <span class="mono">{summary.accepted} accepted</span>
      <span>·</span>
      <span class="mono">{summary.rejected.length} rejected</span>
      {#if summary.droppedHeaders > 0}
        <span>· {summary.droppedHeaders} headers dropped</span>
      {/if}
      {#if summary.fatalError}
        <span class="danger-text">· Error: {summary.fatalError}</span>
      {/if}
      {#if summary.rejected.length > 0}
        <ul class="reject-list">
          {#each summary.rejected.slice(0, 10) as r, idx (`${r.url}-${idx}`)}
            <li class="mono">{r.code}: {r.url}</li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if paginationLinks.length > 0}
    <section class="toolbar pager-helper" aria-label="Detected gallery pages">
      <span class="muted">Detected gallery pages:</span>
      {#each paginationLinks as pl (pl.pageNumber)}
        <button type="button" class="btn" onclick={() => openPaginationTab(pl.url)}>
          Open {pl.label}
        </button>
      {/each}
    </section>
  {/if}

  {#if groupMode !== "none"}
    <section class="packages" aria-label="Nested packages">
      {#each packages as pkg (pkg.key)}
        {@const isOpen = !collapsedPackages.has(pkg.key)}
        <div class="pkg-card">
          <div class="pkg-head">
            <button
              type="button"
              class="pkg-toggle"
              aria-expanded={isOpen}
              onclick={() => togglePackageCollapse(pkg.key)}
            >
              <span>{isOpen ? "▾" : "▸"}</span>
              <strong>{pkg.label}</strong>
              <span class="mono muted">({pkg.items.length})</span>
            </button>
            <div class="btn-group">
              <button type="button" class="btn" onclick={() => selectPackage(pkg.items, true)}>
                Select all
              </button>
              <button type="button" class="btn" onclick={() => selectPackage(pkg.items, false)}>
                Clear
              </button>
            </div>
          </div>
          {#if isOpen}
            <ul class="pkg-list">
              {#each pkg.items.slice(0, LINKGRABBER_PAGE_SIZE) as item (item.id)}
                <li class="pkg-item" class:selected={selectedIds.has(item.id)}>
                  <label class="check">
                    <input
                      type="checkbox"
                      checked={selectedIds.has(item.id)}
                      onchange={() => toggleRow(item.id)}
                    />
                    <span class="mono" title={item.url}>{item.filename}</span>
                  </label>
                  <span class="type-badge">{item.preset}</span>
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      {/each}
    </section>
  {:else}
  <div class="table-wrap">
    <table class="grid" aria-label="Captured links">
      <thead>
        <tr>
          <th class="col-sel"><span class="sr-only">Select</span></th>
          <th>File</th>
          <th>Host</th>
          <th>Ext</th>
          <th>Type</th>
          <th>Tag</th>
        </tr>
      </thead>
      <tbody>
        {#each pageItems as item (item.id)}
          <tr
            class="row-item"
            class:selected={selectedIds.has(item.id)}
            onclick={() => toggleRow(item.id)}
          >
            <td class="col-sel">
              <input
                type="checkbox"
                checked={selectedIds.has(item.id)}
                aria-label={`Select ${item.filename}`}
                onclick={(e) => e.stopPropagation()}
                onchange={() => toggleRow(item.id)}
              />
            </td>
            <td class="cell-file" title={item.url}>
              <div class="fname">{item.filename}</div>
              {#if item.text}
                <div class="ftext">{item.text}</div>
              {/if}
            </td>
            <td class="mono muted">{item.host}</td>
            <td class="mono">{item.ext || "—"}</td>
            <td><span class="type-badge">{item.preset}</span></td>
            <td class="mono muted">{item.tag}</td>
          </tr>
        {:else}
          <tr>
            <td colspan="6" class="empty">No links match the current filter.</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
  {/if}

  {#if totalPages > 1 && groupMode === "none"}
    <nav class="pager" aria-label="Pagination">
      <button
        type="button"
        class="btn"
        disabled={pageIndex === 0}
        onclick={() => (pageIndex = Math.max(0, pageIndex - 1))}
      >
        Previous
      </button>
      <span class="mono muted">Page {pageIndex + 1} of {totalPages}</span>
      <button
        type="button"
        class="btn"
        disabled={pageIndex + 1 >= totalPages}
        onclick={() => (pageIndex = Math.min(totalPages - 1, pageIndex + 1))}
      >
        Next
      </button>
    </nav>
  {/if}

  <p class="sr-only" role="status" aria-live="polite">{liveNotice}</p>
</main>

<style>
  .group-picker {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    color: var(--text-secondary);
  }
  .group-picker select,
  .group-regex {
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    padding: 4px var(--sp-2);
    font-size: var(--fs-sm);
  }
  .pager-helper {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
  }
  .packages {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .pkg-card {
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
  }
  .pkg-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .pkg-toggle {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    background: transparent;
    border: none;
    color: var(--text-primary);
    cursor: pointer;
    font: inherit;
  }
  .pkg-list {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .pkg-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .pkg-item.selected {
    background: var(--bg-selected);
  }
  .shell {
    max-width: 1120px;
    margin: 0 auto;
    padding: var(--sp-3);
    background: var(--bg-app);
    color: var(--text-primary);
    font-family: var(--font-sans);
    font-size: var(--fs-sm);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .header {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--sp-2);
    padding-bottom: var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .header h1 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .subtitle {
    margin: 2px 0 0;
    color: var(--text-secondary);
    font-size: var(--fs-xs);
  }
  .header-meta {
    display: flex;
    gap: var(--sp-1);
    flex-shrink: 0;
  }
  .badge {
    padding: 2px var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    font-size: var(--fs-xs);
  }
  .badge-accent {
    border-color: var(--accent);
    color: var(--accent);
  }
  .toolbar,
  .summary {
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    padding: var(--sp-2);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .preset-row,
  .btn-group,
  .actions-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
  }
  .actions-bar {
    justify-content: space-between;
  }
  .filter-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: var(--sp-2);
  }
  .seq-row {
    flex-direction: row;
    flex-wrap: wrap;
    align-items: flex-end;
  }
  .flex1 {
    flex: 1;
    min-width: 240px;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .field input {
    height: 28px;
    padding: 0 6px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: var(--fs-xs);
  }
  .chip,
  .btn {
    height: 28px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .chip.active,
  .btn-primary {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent);
  }
  .btn:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
  .chip:focus-visible,
  .btn:focus-visible,
  .field input:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 2px;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-xs);
    margin-right: var(--sp-1);
  }
  .alert {
    margin: 0;
    padding: 4px var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    font-size: var(--fs-xs);
    width: 100%;
    box-sizing: border-box;
  }
  .alert.warn {
    border-color: var(--status-warning);
    color: var(--status-warning);
  }
  .alert.danger,
  .danger-text {
    border-color: var(--status-danger);
    color: var(--status-danger);
  }
  .reject-list {
    margin: 4px 0 0;
    padding-left: 18px;
    font-size: var(--fs-xs);
  }
  .table-wrap {
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    overflow-x: auto;
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-xs);
  }
  .grid th,
  .grid td {
    text-align: left;
    padding: 6px var(--sp-2);
    border-bottom: var(--hairline) solid var(--line-hairline);
    vertical-align: top;
  }
  .grid th {
    background: var(--bg-subtle);
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
  }
  .row-item {
    content-visibility: auto;
    contain-intrinsic-size: 0 36px;
    cursor: pointer;
  }
  .row-item:hover {
    background: var(--bg-hover);
  }
  .row-item.selected {
    background: var(--bg-subtle);
  }
  .col-sel {
    width: 32px;
  }
  .cell-file {
    max-width: 420px;
  }
  .fname {
    font-weight: var(--fw-medium);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ftext {
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .type-badge {
    padding: 1px 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    color: var(--text-secondary);
  }
  .mono {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }
  .muted {
    color: var(--text-secondary);
  }
  .empty {
    text-align: center;
    padding: var(--sp-3);
    color: var(--text-secondary);
  }
  .pager {
    display: flex;
    justify-content: center;
    align-items: center;
    gap: var(--sp-2);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
</style>
