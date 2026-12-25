<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import Icon from "./lib/brand/Icon.svelte";
  import { messageOf } from "./lib/errors";
  import { formatBytes, formatPercent } from "./lib/format";
  import { api } from "./lib/ipc";
  import { applyTheme } from "./lib/theme";
  import type { FolderChoice, SaveItemView } from "./lib/types";

  const MAX_RECENT = 4;

  let items = $state<SaveItemView[]>([]);
  /** What the user typed, by download. */
  let names = $state<Record<string, string>>({});
  let recentFolders = $state<string[]>([]);
  let chosen = $state<{ path: string; choice: FolderChoice } | null>(null);
  let stopAsking = $state(false);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let saveButton = $state<HTMLButtonElement | null>(null);
  let unlisteners: (() => void)[] = [];
  let closed = false;

  const own = $derived([...new Set(items.map((i) => i.folder))]);
  const folder = $derived(
    chosen?.path ?? (own.length > 1 ? "Each file in its own folder" : (own[0] ?? "")),
  );
  const loading = $derived(items.some((i) => i.state !== "Completed"));

  async function refresh() {
    try {
      const shown = await api.getSavePrompt();
      if (closed) return;
      items = shown.items;
      recentFolders = shown.recentFolders.slice(0, MAX_RECENT);
      // The place in the list may have changed.
      const { choice, path } = chosen ?? {};
      if (typeof choice === "object") {
        const recent = shown.recentFolders.indexOf(path ?? "");
        chosen = recent < 0 ? null : { path: path ?? "", choice: { recent } };
      }
      applyTheme(shown.theme);
    } catch (err) {
      error = messageOf(err, "The downloads could not be read.");
    }
  }

  function progress(item: SaveItemView): string {
    if (item.state === "Completed") return `${formatBytes(item.totalBytes)}, already here`;
    if (item.state === "Failed") return "The download failed";
    if (!item.totalBytes) return `${formatBytes(item.downloadedBytes)} loaded, size not known`;
    const percent = Math.floor(formatPercent(item.downloadedBytes, item.totalBytes));
    return `${formatBytes(item.totalBytes)}, ${percent}% loaded`;
  }

  async function browse() {
    error = null;
    try {
      const { path } = await api.pickSaveFolder();
      if (path) chosen = { path, choice: "picked" };
    } catch (err) {
      error = messageOf(err, "The folder picker could not be opened.");
    }
  }

  async function answer(send: () => Promise<void>, fallback: string) {
    if (busy) return;
    busy = true;
    error = null;
    try {
      await send();
    } catch (err) {
      error = messageOf(err, fallback);
      await refresh();
    } finally {
      busy = false;
    }
  }

  const save = () =>
    answer(
      () =>
        api.finishSavePrompt({
          items: items.map(({ id, filename }) => ({ id, filename: names[id] ?? filename })),
          folder: chosen?.choice ?? null,
          stopAsking,
        }),
      "The file could not be saved there.",
    );
  /** Like the close button of the window: every file stays where it is. */
  const leave = () =>
    answer(
      () =>
        api.finishSavePrompt({
          items: items.map(({ id, filename }) => ({ id, filename })),
          folder: null,
          stopAsking: false,
        }),
      "The window could not be closed.",
    );
  const discard = () => answer(api.discardSavePrompt, "The download could not be cancelled.");

  onMount(async () => {
    await refresh();
    // Not the name: the user may still be typing for the browser.
    saveButton?.focus();
    const added = await Promise.all([
      api.onSavePromptChanged(() => void refresh()),
      api.onDownloadEvent(() => void refresh()),
      api.onThemeChanged(applyTheme),
      api.onProgress((p) => {
        for (const now of p.items) {
          const item = items.find((i) => i.id === now.id);
          if (item) Object.assign(item, { downloadedBytes: now.downloadedBytes });
        }
      }),
    ]).catch(() => [] as (() => void)[]);
    if (closed) for (const u of added) u();
    else unlisteners = added;
  });

  onDestroy(() => {
    closed = true;
    for (const u of unlisteners) u();
  });
</script>

<svelte:window
  onkeydown={(e) => {
    if (e.key === "Escape") void leave();
  }}
/>

<form
  aria-label="Save download"
  onsubmit={(e) => {
    e.preventDefault();
    void save();
  }}
>
  <div class="files">
    {#each items as item (item.id)}
      <label class="field">
        <span class="about">
          <span class="ellipsis">From {item.site}</span>
          <span class="size">{progress(item)}</span>
        </span>
        <input
          type="text"
          aria-label="File name"
          value={names[item.id] ?? item.filename}
          oninput={(e) => (names[item.id] = e.currentTarget.value)}
          autocomplete="off"
          spellcheck="false"
        />
      </label>
    {/each}
  </div>

  <div class="field">
    <span id="save-folder">Save in</span>
    <div class="inline">
      <span class="path" role="group" aria-labelledby="save-folder" title={folder}>{folder}</span>
      <button type="button" class="btn" onclick={() => void browse()}>
        <Icon name="folder" size={16} />
        <span>Browse…</span>
      </button>
    </div>
    {#if recentFolders.length > 0}
      <div class="recent" role="group" aria-label="Recent folders">
        {#each recentFolders as path, recent (path)}
          <button
            type="button"
            class="btn small"
            title={path}
            aria-label={path}
            aria-pressed={folder === path}
            onclick={() => (chosen = { path, choice: { recent } })}
          >
            <span class="ellipsis">{path.split(/[\\/]/).filter(Boolean).at(-1) ?? path}</span>
          </button>
        {/each}
      </div>
    {/if}
  </div>

  <label class="check">
    <input type="checkbox" bind:checked={stopAsking} />
    <span>Do not ask again. Settings, General has the same switch.</span>
  </label>

  {#if error}<p class="message err" role="alert">{error}</p>{/if}

  <div class="actions">
    <button type="button" class="btn" disabled={busy} onclick={() => void discard()}>
      {loading ? "Cancel download" : "Delete file"}
    </button>
    <button bind:this={saveButton} type="submit" class="btn primary" disabled={busy}>Save</button>
  </div>
</form>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    height: 100%;
    padding: 20px;
    background: var(--bg-surface);
  }
  .files {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-height: 0;
    overflow-y: auto;
  }
  .actions {
    margin-top: auto;
    padding-top: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .about {
    display: flex;
    gap: var(--sp-2);
    justify-content: space-between;
    min-width: 0;
    font-size: var(--fs-xs);
    color: var(--text-muted);
  }
  .size {
    flex: none;
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
    color: var(--text-secondary);
  }
  .path {
    flex: 1;
    align-self: center;
    min-width: 0;
    padding: 7px 10px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-size: var(--fs-sm);
    color: var(--text-primary);
  }
  .recent {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .recent .btn {
    max-width: 120px;
  }
</style>
