<script lang="ts">
  import { focusTrap, openDialogs } from "../focusTrap";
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

  let query = $state("");
  let activeIndex = $state(0);
  let searchResults = $state<DownloadRow[]>([]);
  let searchTimer: ReturnType<typeof setTimeout> | null = null;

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
      query = "";
      activeIndex = 0;
      searchResults = [];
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
          activeIndex = 0;
        })
        .catch(() => {
          searchResults = [];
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
  <div
    class="scrim"
    role="presentation"
    style:z-index={60 + openDialogs()}
    onclick={closeAndRestore}
  >
    <div
      class="palette"
      role="dialog"
      aria-modal="true"
      aria-label="Command palette"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={handleKeydown}
      use:focusTrap={{ onEscape: closeAndRestore }}
    >
      <div class="input-row">
        <span class="badge">
          {#if mode === "url"}Link
          {:else if mode === "search"}Search
          {:else}Command
          {/if}
        </span>
        <input
          data-autofocus
          type="text"
          bind:value={query}
          placeholder="Type a command, /history, or paste a link…"
          aria-label="Command palette input"
        />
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
                <kbd>{cmd.shortcut}</kbd>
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
    display: flex;
    justify-content: center;
    align-items: flex-start;
    padding-top: 12vh;
  }
  .palette {
    width: min(620px, 92vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-dialog);
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .input-row {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 48px;
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .input-row input {
    flex: 1;
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-md);
    outline: none;
  }
  .input-row input::placeholder {
    color: var(--text-muted);
    opacity: 1;
  }
  .results {
    max-height: 380px;
    overflow: auto;
    padding: 6px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .item {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    min-height: 36px;
    padding: 0 10px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
    transition: background-color var(--t-fast) ease;
  }
  .item:hover,
  .item.active {
    background: var(--bg-selected);
  }
  .group {
    color: var(--text-muted);
    margin-right: 6px;
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
  }
  .empty {
    padding: var(--sp-4);
    text-align: center;
    font-size: var(--fs-sm);
    color: var(--text-muted);
  }
</style>
