<script lang="ts">
  import { onMount } from "svelte";
  import { SvelteSet } from "svelte/reactivity";
  import { browser } from "wxt/browser";
  import { ask } from "../../src/lib/ask";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { isValidCaptureKey, type CapturePayload } from "../../src/lib/collector";
  import { whyKept } from "../../src/lib/failure";
  import {
    dedupLinks,
    detectPaginationLinks,
    expandPaginationSeries,
    expandSequence,
    filterLinksSlice,
    groupIntoPackages,
    LINKGRABBER_PAGE_SIZE,
    normalizeDedupKey,
    parseExtensionList,
    type BatchSendSummary,
    type GrabberItem,
    type LinkPreset,
    type PackageGroupMode,
  } from "../../src/lib/linkgrabber";
  import { MAX_PAGES, readPages, siteAccess } from "../../src/lib/morePages";

  const PRESETS: Array<{ id: LinkPreset; label: string }> = [
    { id: "all", label: "All links" },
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

  let pageIndex = $state(0);
  let groupMode = $state<PackageGroupMode>("none");
  let groupRegex = $state("");
  const collapsedPackages = new SvelteSet<string>();
  let seqInput = $state("");
  let seqError = $state("");

  /** Up to which page of the list the links are read. Empty: as far as this page shows. */
  let lastPage = $state<number | null>(null);
  let reading = $state<{ page: number; stop: AbortController } | null>(null);
  /** The access to the website was there before, so it stays. */
  let hadAccess = true;

  let includeCookies = $state(false);
  let startPaused = $state(false);
  let sending = $state(false);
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
  const thisPage = $derived(detectPaginationLinks([{ url: pageUrl }], pageUrl)[0]?.pageNumber ?? 1);
  const farthest = $derived(Math.min(MAX_PAGES, paginationLinks.at(-1)?.pageNumber ?? 1));
  const selectedCount = $derived(selectedIds.size);
  const counts = $derived.by(() => {
    const out: Partial<Record<GrabberItem["preset"] | "all", number>> = { all: allItems.length };
    for (const item of allItems) out[item.preset] = (out[item.preset] ?? 0) + 1;
    return out;
  });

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

  /** Reads the links of the other pages too. The browser asks for the access to this website first. */
  async function collectPages(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const list = paginationLinks.map((link) => link.url);
    const site = siteAccess(list[0] ?? "");
    if (reading || !site) return;
    // At once: the browser shows its question only in the handler of a click.
    const access = { origins: [site] };
    const granted = browser.permissions.request(access);
    const stop = new AbortController();
    const pages = expandPaginationSeries(list, lastPage ?? farthest)
      .map((url, i) => ({ url, page: i + 1 }))
      .filter(({ page }) => page !== thisPage);
    reading = { page: pages[0]?.page ?? 1, stop };
    try {
      if (!(await granted)) {
        liveNotice = "Without the permission, the other pages are not read.";
        return;
      }
      const found = await readPages(
        pages.map(({ url }) => url),
        allItems.map(({ url }) => url),
        stop.signal,
        (at) => (reading = { page: pages[at]?.page ?? at + 1, stop }),
      );
      const before = allItems.length;
      allItems = dedupLinks([...allItems, ...found.links]);
      await applyFilter();
      const added = (allItems.length - before).toLocaleString();
      liveNotice =
        found.pages > 0
          ? `Added ${added} links from ${found.pages} more ${found.pages === 1 ? "page" : "pages"}.`
          : "The other pages have no new links.";
    } catch {
      liveNotice = "The other pages could not be read.";
    } finally {
      reading = null;
      if (!hadAccess) void browser.permissions.remove(access).catch(() => {});
    }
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
    if (result.invalidRegex) {
      regexError = "This pattern is not a valid regular expression.";
      filteredItems = [];
    } else {
      filteredItems = result.items;
      regexAborted = result.aborted;
    }
    if (result.truncatedPattern) {
      regexError = "Only the first 256 characters of the pattern are used.";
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

  function onAddSequence(e: SubmitEvent): void {
    e.preventDefault();
    seqError = "";
    const res = expandSequence(seqInput);
    if (!res.ok) {
      seqError = res.error ?? "This pattern does not work.";
      return;
    }
    const before = allItems.length;
    const generated = res.urls.map((url) => ({ url, text: "", tag: "a" as const }));
    allItems = dedupLinks([...allItems, ...generated]);
    // An address with a "#" part is stored without it, so the keys are compared, not the addresses.
    const keys = new Set(res.urls.map((url) => normalizeDedupKey(url)));
    for (const item of allItems) if (keys.has(item.dedupKey)) selectedIds.add(item.id);
    seqInput = "";
    const added = allItems.length - before;
    liveNotice =
      added === res.urls.length
        ? `Added ${added} links.`
        : `Added ${added} links. The other ${res.urls.length - added} were in the list already.`;
    void applyFilter();
  }

  async function onSendSelected(): Promise<void> {
    if (sending) return;
    const chosen = allItems.filter((i) => selectedIds.has(i.id));
    if (chosen.length === 0) {
      liveNotice = "Select a link first.";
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
        liveNotice = "Without the permission, the links are sent without your login.";
      }
    }
    sending = true;
    summary = null;
    try {
      const res = await ask<BatchSendSummary>({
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
      });
      if (res && typeof res === "object" && "accepted" in res) {
        summary = res;
        liveNotice = `Sent ${res.accepted} of ${res.total} links to Downdeck.`;
      } else {
        liveNotice = "Downdeck did not answer. No link was sent.";
      }
    } catch {
      liveNotice = "The links were not sent.";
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
          const site = siteAccess(paginationLinks[0]?.url ?? "");
          if (site) hadAccess = await browser.permissions.contains({ origins: [site] });
        }
      } catch {
        liveNotice = "The links of the page could not be loaded.";
      }
    })();
  });
</script>

<main>
  <header>
    <h1 title="LinkGrabber"><BrandMark size={26} /><span class="sr-only">LinkGrabber</span></h1>
    <div class="titles">
      <strong class="ellipsis">{pageTitle || pageUrl || "Collect links"}</strong>
      <span class="hint ellipsis">
        {#if pageTitle || pageUrl}
          {allItems.length.toLocaleString()} different links{truncated ? ", only the first 5,000 are read" : ""}
        {:else}
          Click “Collect the links of this page” in the Downdeck popup, or add numbered links here.
        {/if}
      </span>
    </div>
    <label class="search">
      <span class="sr-only">Search the links</span>
      <Icon name="search" size={16} />
      <input
        type="search"
        class="input"
        bind:value={search}
        placeholder="Search by name, site or text"
        oninput={() => void applyFilter()}
      />
    </label>
  </header>

  <div class="columns">
    <aside aria-label="Filters">
      <ul>
        {#each PRESETS as p (p.id)}
          <li>
            <button
              type="button"
              class="type"
              aria-pressed={preset === p.id}
              onclick={() => {
                preset = p.id;
                void applyFilter();
              }}
            >
              {p.label}<span class="num" aria-hidden="true">{counts[p.id]?.toLocaleString() ?? ""}</span>
            </button>
          </li>
        {/each}
      </ul>

      <details class="advanced">
        <summary>More filters</summary>
        <div class="stack">
          <label class="field">
            <span>Only these file types</span>
            <input type="text" bind:value={includeExtsText} placeholder="zip, iso, pdf" oninput={() => void applyFilter()} />
          </label>
          <label class="field">
            <span>Not these file types</span>
            <input type="text" bind:value={excludeExtsText} placeholder="html, svg" oninput={() => void applyFilter()} />
          </label>
          <label class="field">
            <span>Regular expression</span>
            <input
              type="text"
              maxlength="256"
              bind:value={regexPattern}
              placeholder="archive_\d+\.zip$"
              aria-invalid={regexError !== ""}
              oninput={() => void applyFilter()}
            />
          </label>
        </div>
      </details>

      <details class="advanced" open={allItems.length === 0}>
        <summary>Add numbered links</summary>
        <form class="stack" onsubmit={onAddSequence}>
          <label class="field">
            <span>Address with a range</span>
            <input
              type="text"
              bind:value={seqInput}
              placeholder="https:…/part_[001-020].zip"
              aria-invalid={seqError !== ""}
              aria-describedby="seq-help"
              spellcheck="false"
            />
          </label>
          <span id="seq-help" class={seqError ? "error" : "hint"} role={seqError ? "alert" : undefined}>
            {seqError || "[001-020] stands for 20 links."}
          </span>
          <button type="submit" class="btn"><Icon name="plus" size={16} /> Add links</button>
        </form>
      </details>

      {#if paginationLinks.length > 0}
        <section class="pages" aria-labelledby="pages-title">
          <h2 id="pages-title">Other pages of this list</h2>
          <div>
            {#each paginationLinks as pl (pl.pageNumber)}
              <button type="button" class="btn small" onclick={() => openPaginationTab(pl.url)}>Open {pl.label}</button>
            {/each}
          </div>
          <form onsubmit={(e) => void collectPages(e)}>
            <label>
              Up to page
              <input
                type="number"
                class="input"
                min="1"
                max={MAX_PAGES}
                placeholder={String(farthest)}
                bind:value={lastPage}
              />
            </label>
            {#if reading}
              <button type="button" class="btn small" onclick={() => reading?.stop.abort()}>Stop</button>
            {:else}
              <button type="submit" class="btn small primary">Collect their links</button>
            {/if}
          </form>
          <p class="hint" role="status">
            {reading
              ? `Reading page ${reading.page}…`
              : "Each page opens for a moment in a tab in the background."}
          </p>
        </section>
      {/if}
    </aside>

    <section class="sheet" aria-label="Links">
      <div class="viewbar">
        <span class="shown">{filteredItems.length.toLocaleString()} shown</span>
        <button type="button" class="btn small ghost" onclick={selectAllFiltered}>Select all shown</button>
        <button type="button" class="btn small ghost" onclick={invertFiltered}>Invert</button>
        <button type="button" class="btn small ghost" disabled={selectedCount === 0} onclick={clearSelection}>
          Clear selection
        </button>
        <span class="group">
          {#if groupMode === "regex"}
            <input
              type="text"
              class="input"
              maxlength="256"
              bind:value={groupRegex}
              placeholder="^(season_\d+)"
              aria-label="Regular expression for the groups"
            />
          {/if}
          <select class="input" bind:value={groupMode} aria-label="Group the links">
            <option value="none">No groups</option>
            <option value="domain">Group by site</option>
            <option value="preset">Group by type</option>
            <option value="regex">Group by pattern</option>
          </select>
        </span>
      </div>

      {#if regexError || regexAborted}
        <p class="message warn" role="alert">
          {regexError || "The pattern takes too long. Only a part of the links was compared."}
        </p>
      {/if}
      {#if summary}
        <div class="message summary" role="status">
          <strong>{summary.accepted} accepted, {summary.rejected.length} rejected</strong>
          {#if summary.droppedHeaders > 0}
            <span>{summary.droppedHeaders} headers were left out.</span>
          {/if}
          {#if summary.fatalError}<span class="error">{whyKept(summary.fatalError)}</span>{/if}
          {#if summary.rejected.length > 0}
            <ul>
              {#each summary.rejected.slice(0, 10) as r, idx (`${r.url}-${idx}`)}
                <li>{whyKept(r.code)} <span class="hint">{r.url}</span></li>
              {/each}
              {#if summary.rejected.length > 10}<li class="hint">and {summary.rejected.length - 10} more</li>{/if}
            </ul>
          {/if}
        </div>
      {/if}

      <div class="scroll">
        {#if filteredItems.length === 0}
          <p class="empty">
            {allItems.length === 0 ? "There are no links here yet." : "No link matches these filters."}
          </p>
        {:else if groupMode !== "none"}
          {#each packages as pkg (pkg.key)}
            {@const isOpen = !collapsedPackages.has(pkg.key)}
            <section class="pkg">
              <div class="pkg-head">
                <button
                  type="button"
                  class="pkg-toggle"
                  aria-expanded={isOpen}
                  onclick={() => togglePackageCollapse(pkg.key)}
                >
                  <Icon name={isOpen ? "chevron-down" : "chevron-right"} size={16} />
                  <strong class="ellipsis" class:type-name={groupMode === "preset"}>{pkg.label}</strong>
                  <span class="hint">{pkg.items.length.toLocaleString()}</span>
                </button>
                <button type="button" class="btn small ghost" onclick={() => selectPackage(pkg.items, true)}>
                  Select all
                </button>
                <button type="button" class="btn small ghost" onclick={() => selectPackage(pkg.items, false)}>
                  Clear
                </button>
              </div>
              {#if isOpen}
                {@render table(pkg.items.slice(0, LINKGRABBER_PAGE_SIZE), pkg.label)}
                {#if pkg.items.length > LINKGRABBER_PAGE_SIZE}
                  <p class="hint more">
                    and {(pkg.items.length - LINKGRABBER_PAGE_SIZE).toLocaleString()} more, which “Select all” selects too
                  </p>
                {/if}
              {/if}
            </section>
          {/each}
        {:else}
          {@render table(pageItems, "Captured links")}
        {/if}
      </div>

      {#if totalPages > 1 && groupMode === "none"}
        <nav aria-label="Pagination">
          <button type="button" class="btn small" disabled={pageIndex === 0} onclick={() => (pageIndex -= 1)}>
            Previous
          </button>
          <span class="hint">Page {pageIndex + 1} of {totalPages}</span>
          <button
            type="button"
            class="btn small"
            disabled={pageIndex + 1 >= totalPages}
            onclick={() => (pageIndex += 1)}
          >
            Next
          </button>
        </nav>
      {/if}
    </section>
  </div>

  <footer class="deck">
    <div class="reading">
      <strong class="selected-count">{selectedCount.toLocaleString()} selected</strong>
      <span role="status" aria-live="polite">{liveNotice}</span>
    </div>
    <label class="check"><input type="checkbox" bind:checked={includeCookies} /> Include login cookies</label>
    <label class="check"><input type="checkbox" bind:checked={startPaused} /> Start paused</label>
    <button
      type="button"
      class="btn primary"
      disabled={sending || selectedCount === 0}
      onclick={() => void onSendSelected()}
    >
      <Icon name="download" size={16} />
      {sending ? "Sending…" : `Send selected (${selectedCount})`}
    </button>
  </footer>
</main>

{#snippet table(items: GrabberItem[], label: string)}
  <table aria-label={label}>
    <colgroup><col class="tick" /><col /><col class="site" /><col class="kind" /></colgroup>
    <thead class:sr-only={groupMode !== "none"}>
      <tr>
        <th class="tick"><span class="sr-only">Select</span></th>
        <th>Name</th>
        <th class="site">Site</th>
        <th class="kind">Type</th>
      </tr>
    </thead>
    <tbody>
      {#each items as item (item.id)}
        <tr class:selected={selectedIds.has(item.id)} onclick={() => toggleRow(item.id)}>
          <td class="tick">
            <input
              type="checkbox"
              checked={selectedIds.has(item.id)}
              aria-label={`Select ${item.filename}`}
              onclick={(e) => e.stopPropagation()}
              onchange={() => toggleRow(item.id)}
            />
          </td>
          <td title={item.url}>
            <div class="name ellipsis">{item.filename}</div>
            {#if item.text && item.text !== item.filename}<div class="hint ellipsis">{item.text}</div>{/if}
          </td>
          <td class="site ellipsis">{item.host}</td>
          <td class="kind">{item.preset}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/snippet}

<style>
  main {
    display: flex;
    flex-direction: column;
    height: 100vh;
    background: var(--bg-app);
    font-size: var(--fs-sm);
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-3);
    height: 60px;
    padding: 0 var(--sp-4);
  }
  .titles {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .titles strong {
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
    line-height: 20px;
  }
  .search {
    position: relative;
    display: flex;
    flex: 0 1 340px;
    align-items: center;
  }
  .search > :global(.icon) {
    position: absolute;
    left: 10px;
    color: var(--text-muted);
    pointer-events: none;
  }
  .search input {
    width: 100%;
    height: 34px;
    padding-left: 34px;
  }
  .columns {
    display: flex;
    flex: 1;
    min-height: 0;
  }
  aside {
    display: flex;
    flex: none;
    flex-direction: column;
    gap: var(--sp-4);
    width: 248px;
    padding: 0 var(--sp-3) var(--sp-4);
    overflow-y: auto;
  }
  aside > :not(ul) {
    padding: 0 10px;
  }
  .type {
    display: flex;
    align-items: center;
    justify-content: space-between;
    width: 100%;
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
  .type:hover {
    background: var(--bg-subtle);
    color: var(--text-primary);
  }
  .type[aria-pressed="true"] {
    background: var(--bg-selected);
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .type .num {
    color: var(--text-muted);
    font-size: var(--fs-xs);
  }
  .pages > div {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    margin-top: var(--sp-2);
  }
  .pages form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    margin: var(--sp-3) 0 var(--sp-1);
  }
  .pages input {
    width: 60px;
    margin-left: var(--sp-1);
  }
  h2 {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  .sheet {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    border: solid var(--line-hairline);
    border-width: var(--hairline) 0 0 var(--hairline);
    border-top-left-radius: var(--radius-lg);
    background: var(--bg-surface);
    overflow: hidden;
  }
  .viewbar {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
    padding: var(--sp-2) var(--sp-4);
  }
  .shown {
    margin-right: var(--sp-2);
    font-weight: var(--fw-semibold);
    font-variant-numeric: tabular-nums;
  }
  .group {
    display: flex;
    gap: var(--sp-2);
    margin-left: auto;
  }
  .sheet > .message {
    margin: 0 var(--sp-4) var(--sp-2);
  }
  .summary {
    flex: none;
    max-height: 30%;
    overflow-y: auto;
  }
  .scroll {
    flex: 1;
    min-height: 0;
    border-top: var(--hairline) solid var(--line-hairline);
    overflow-y: auto;
  }
  .empty {
    padding: 72px var(--sp-4);
    color: var(--text-secondary);
    font-size: var(--fs-md);
    text-align: center;
  }
  table {
    width: 100%;
    border-spacing: 0;
    table-layout: fixed;
  }
  th {
    position: sticky;
    top: 0;
    z-index: 1;
    height: 30px;
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
    color: var(--text-muted);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    text-align: left;
  }
  :is(th, td) {
    padding: 0 var(--sp-3) 0 0;
  }
  td {
    height: 42px;
    line-height: 16px;
  }
  .tick {
    width: 48px;
  }
  :is(th, td).tick {
    padding: 0 var(--sp-4);
  }
  .tick input {
    display: block;
  }
  .site {
    width: 24%;
  }
  .kind {
    width: 110px;
  }
  .kind,
  .type-name {
    text-transform: capitalize;
  }
  td:is(.site, .kind) {
    color: var(--text-secondary);
  }
  tr {
    content-visibility: auto;
    contain-intrinsic-size: auto 42px;
  }
  tbody tr {
    cursor: pointer;
  }
  tbody tr:hover {
    background: var(--bg-hover);
  }
  tbody tr.selected {
    background: var(--bg-selected);
  }
  .name {
    font-weight: var(--fw-medium);
  }
  .pkg-head {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    padding: 6px var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
    background: var(--bg-app);
  }
  .pkg-toggle {
    display: flex;
    flex: 1;
    align-items: center;
    gap: var(--sp-2);
    min-width: 0;
    min-height: 26px;
    padding: 0;
    border: 0;
    background: none;
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .more {
    padding: var(--sp-2) var(--sp-4) var(--sp-3) 48px;
  }
  nav {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    gap: var(--sp-3);
    padding: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  @media (max-width: 859px) {
    main {
      height: auto;
      min-height: 100vh;
    }
    header,
    .deck {
      flex-wrap: wrap;
      height: auto;
      padding-block: var(--sp-3);
    }
    .search {
      flex: 1 0 100%;
    }
    .deck {
      position: sticky;
      bottom: 0;
      z-index: 2;
    }
    .columns {
      flex-direction: column;
    }
    aside {
      width: auto;
      overflow: visible;
    }
    aside > ul {
      display: flex;
      flex-wrap: wrap;
      gap: var(--sp-1);
    }
    .type {
      gap: 6px;
    }
    .sheet {
      flex: 1;
      border-left: 0;
      border-radius: 0;
      overflow: visible;
    }
    .scroll {
      overflow: visible;
    }
    .site {
      display: none;
    }
  }
</style>
