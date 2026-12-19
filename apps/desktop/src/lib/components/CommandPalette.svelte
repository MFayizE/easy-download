<script lang="ts">
  import { formatStateLabel } from "../format";
  import type { DownloadRow, SearchHistoryView } from "../types";

  export interface PaletteCommand {
    id: string;
    label: string;
    group: string;
    shortcut?: string;
    run: () => void | Promise<void>;
  }

  let {
    open,
    commands,
    recentCommandIds,
    onClose,
    onExecuteCommand,
    onQuickAdd,
    onSearchHistory,
    onSelectRow,
  }: {
    open: boolean;
    commands: readonly PaletteCommand[];
    recentCommandIds: readonly string[];
    onClose: () => void;
    onExecuteCommand: (id: string) => void;
    onQuickAdd: (url: string, startPaused: boolean) => Promise<void>;
    onSearchHistory: (query: string) => Promise<SearchHistoryView>;
    onSelectRow: (row: DownloadRow) => void;
  } = $props();

  let inputEl = $state<HTMLInputElement | null>(null);
  let dialogEl = $state<HTMLDivElement | null>(null);
  let query = $state("");
  let activeIndex = $state(0);
  let searchResults = $state<DownloadRow[]>([]);
  let searchElapsedMs = $state<number | null>(null);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;
  let previouslyFocused: HTMLElement | null = null;

  let trimmed = $derived(query.trim());
  let mode = $derived<"url" | "search" | "command" | "default">(
    trimmed.startsWith("+") || /^https?:\/\//i.test(trimmed)
      ? "url"
      : trimmed.startsWith("/")
        ? "search"
        : trimmed.startsWith(">")
          ? "command"
          : "default",
  );
  let urlCandidate = $derived(trimmed.startsWith("+") ? trimmed.slice(1).trim() : trimmed);

  let filteredCommands = $derived.by(() => {
    const q = (mode === "command" ? trimmed.slice(1) : trimmed).trim().toLowerCase();
    const list = q
      ? commands.filter(
          (c) => c.label.toLowerCase().includes(q) || c.group.toLowerCase().includes(q),
        )
      : [...commands].sort((a, b) => {
          const ai = recentCommandIds.indexOf(a.id);
          const bi = recentCommandIds.indexOf(b.id);
          if (ai === -1 && bi === -1) return 0;
          if (ai === -1) return 1;
          if (bi === -1) return -1;
          return ai - bi;
        });
    return list.slice(0, 12);
  });

  $effect(() => {
    if (open) {
      previouslyFocused = document.activeElement as HTMLElement | null;
      query = "";
      activeIndex = 0;
      searchResults = [];
      searchElapsedMs = null;
      queueMicrotask(() => inputEl?.focus());
    } else if (previouslyFocused) {
      previouslyFocused.focus();
      previouslyFocused = null;
    }
  });

  $effect(() => {
    if (!open || mode !== "search") {
      if (searchTimer) {
        clearTimeout(searchTimer);
        searchTimer = null;
      }
      return;
    }
    const raw = trimmed.slice(1);
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      void onSearchHistory(raw)
        .then((res) => {
          searchResults = res.items;
          searchElapsedMs = res.elapsedMs;
          activeIndex = 0;
        })
        .catch(() => {
          searchResults = [];
          searchElapsedMs = null;
        });
    }, 120);
  });

  function closeAndRestore() {
    if (searchTimer) {
      clearTimeout(searchTimer);
      searchTimer = null;
    }
    onClose();
  }

  async function runQuickAdd(startPaused: boolean) {
    if (!/^https?:\/\//i.test(urlCandidate)) return;
    await onQuickAdd(urlCandidate, startPaused);
    closeAndRestore();
  }

  function handleKeydown(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      closeAndRestore();
      return;
    }
    if (e.key === "Tab" && dialogEl) {
      const focusables = dialogEl.querySelectorAll<HTMLElement>(
        'input, button, [tabindex]:not([tabindex="-1"])',
      );
      if (focusables.length > 0) {
        const first = focusables[0];
        const last = focusables[focusables.length - 1];
        if (e.shiftKey && document.activeElement === first) {
          e.preventDefault();
          last?.focus();
        } else if (!e.shiftKey && document.activeElement === last) {
          e.preventDefault();
          first?.focus();
        }
      }
      return;
    }

    const total = mode === "search" ? searchResults.length : filteredCommands.length;
    if (e.key === "ArrowDown" && total > 0) {
      e.preventDefault();
      activeIndex = (activeIndex + 1) % total;
    } else if (e.key === "ArrowUp" && total > 0) {
      e.preventDefault();
      activeIndex = (activeIndex - 1 + total) % total;
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (mode === "url") {
        void runQuickAdd(e.ctrlKey || e.metaKey);
      } else if (mode === "search") {
        const hit = searchResults[activeIndex];
        if (hit) {
          onSelectRow(hit);
          closeAndRestore();
        }
      } else {
        const cmd = filteredCommands[activeIndex];
        if (cmd) {
          onExecuteCommand(cmd.id);
          void cmd.run();
          closeAndRestore();
        }
      }
    }
  }
</script>

{#if open}
  <div class="scrim" role="presentation" onclick={closeAndRestore}>
    <div
      bind:this={dialogEl}
      class="palette"
      role="dialog"
      aria-modal="true"
      aria-label="Command palette"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={handleKeydown}
    >
      <div class="input-row">
        <span class="mode-tag">
          {#if mode === "url"}URL
          {:else if mode === "search"}FTS5
          {:else if mode === "command"}CMD
          {:else}⌘K
          {/if}
        </span>
        <input
          bind:this={inputEl}
          type="text"
          bind:value={query}
          placeholder="Type a command, >commands, /history, or paste https:// URL…"
          aria-label="Command palette input"
        />
        {#if mode === "search" && searchElapsedMs !== null}
          <span class="elapsed num">{searchElapsedMs} ms</span>
        {/if}
      </div>

      <div class="results" role="listbox" aria-label="Palette results">
        {#if mode === "url"}
          <button
            type="button"
            class="item active"
            onclick={() => void runQuickAdd(false)}
          >
            <span>Quick add: <strong class="mono">{urlCandidate}</strong></span>
            <span class="hint">Enter = start · Ctrl+Enter = paused</span>
          </button>
          <button
            type="button"
            class="item"
            onclick={() => void runQuickAdd(true)}
          >
            <span>Add paused</span>
            <span class="hint">Ctrl+Enter</span>
          </button>
        {:else if mode === "search"}
          {#if searchResults.length === 0}
            <div class="empty">Type a search term after <code>/</code> to search history.</div>
          {:else}
            {#each searchResults as row, idx (row.id)}
              <button
                type="button"
                class="item"
                class:active={idx === activeIndex}
                role="option"
                aria-selected={idx === activeIndex}
                onclick={() => {
                  onSelectRow(row);
                  closeAndRestore();
                }}
              >
                <span class="ellipsis">{row.filename}</span>
                <span class="hint">{formatStateLabel(row.state)}</span>
              </button>
            {/each}
          {/if}
        {:else if filteredCommands.length === 0}
          <div class="empty">No matching commands.</div>
        {:else}
          {#each filteredCommands as cmd, idx (cmd.id)}
            <button
              type="button"
              class="item"
              class:active={idx === activeIndex}
              role="option"
              aria-selected={idx === activeIndex}
              onclick={() => {
                onExecuteCommand(cmd.id);
                void cmd.run();
                closeAndRestore();
              }}
            >
              <span>
                <span class="group">{cmd.group} ·</span>
                {cmd.label}
              </span>
              {#if cmd.shortcut}
                <kbd class="kbd">{cmd.shortcut}</kbd>
              {/if}
            </button>
          {/each}
        {/if}
      </div>
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    z-index: 80;
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
  }
  .palette {
    width: min(640px, 90vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .input-row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-2) var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .mode-tag {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    padding: 2px 5px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    color: var(--text-secondary);
    border: var(--hairline) solid var(--line-hairline);
  }
  .input-row input {
    flex: 1;
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-md);
    outline: none;
  }
  .elapsed {
    font-size: var(--fs-xs);
    color: var(--text-muted);
    white-space: nowrap;
  }
  .results {
    max-height: 360px;
    overflow: auto;
    padding: var(--sp-1);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: 7px var(--sp-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  .item:hover,
  .item.active {
    background: var(--bg-selected);
  }
  .group {
    color: var(--text-muted);
    margin-right: 4px;
    font-size: var(--fs-xs);
  }
  .hint {
    color: var(--text-secondary);
    font-size: var(--fs-xs);
    white-space: nowrap;
  }
  .kbd {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    padding: 1px 5px;
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-hairline);
    color: var(--text-secondary);
  }
  .empty {
    padding: var(--sp-3);
    font-size: var(--fs-xs);
    color: var(--text-muted);
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .mono {
    font-family: var(--font-mono);
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
</style>
