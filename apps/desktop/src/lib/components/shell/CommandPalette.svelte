<script lang="ts" module>
  export interface PaletteCommand {
    id: string;
    label: string;
    group: string;
    /** Other words that a user may type for it. */
    words?: string;
    shortcut?: string;
    run: () => void | Promise<void>;
  }
</script>

<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import { fileIcon } from "../../fileKind";
  import { focusTrap, openDialogs } from "../../focusTrap";
  import { formatStateLabel } from "../../format";
  import { keysHere } from "../../shortcuts";
  import type { DownloadRow, SearchHistoryView } from "../../types";

  let {
    commands,
    recentCommandIds,
    onClose,
    onExecuteCommand,
    onQuickAdd,
    onSearchHistory,
    onSelectRow,
  }: {
    commands: readonly PaletteCommand[];
    recentCommandIds: readonly string[];
    onClose: () => void;
    onExecuteCommand: (id: string) => void;
    onQuickAdd: (url: string, startPaused: boolean) => Promise<void>;
    onSearchHistory: (query: string) => Promise<SearchHistoryView>;
    onSelectRow: (row: DownloadRow) => void;
  } = $props();

  /** One line of the list. */
  interface Entry {
    id: string;
    label: string;
    note: string;
    keys?: string | undefined;
    row?: DownloadRow;
    run: () => unknown;
  }

  const MAX_COMMANDS = 12;
  const SEARCH_DELAY_MS = 120;
  const uid = $props.id();

  let query = $state("");
  let active = $state(0);
  let found = $state.raw<DownloadRow[]>([]);
  let list = $state<HTMLElement | null>(null);

  const text = $derived(query.trim());
  const link = $derived.by(() => {
    const address = text.replace(/^\+/, "").trim();
    return /^https?:\/\//i.test(address) ? address : null;
  });
  /** What is searched for in the history, or `null` when it is a command. */
  const wanted = $derived(link === null && text.startsWith("/") ? text.slice(1) : null);

  function rank(id: string): number {
    const at = recentCommandIds.indexOf(id);
    return at < 0 ? Infinity : at;
  }

  const entries = $derived.by((): Entry[] => {
    if (link !== null) {
      const add = (paused: boolean) => () => onQuickAdd(link, paused);
      return [
        { id: "add", label: "Download this link", note: link, keys: "Enter", run: add(false) },
        { id: "add-paused", label: "Add it paused", note: "", keys: "Ctrl+Enter", run: add(true) },
      ];
    }
    if (wanted !== null) {
      return found.map((row) => ({
        id: row.id,
        label: row.filename,
        note: formatStateLabel(row.state, row.pauseReason, row.errorCode),
        row,
        run: () => onSelectRow(row),
      }));
    }
    const words = text.replace(/^>/, "").toLowerCase().split(/\s+/).filter(Boolean);
    const matching = words.length
      ? commands.filter((c) => {
          const all = `${c.label} ${c.group} ${c.words ?? ""}`.toLowerCase();
          return words.every((word) => all.includes(word));
        })
      : [...commands].sort((a, b) => (rank(a.id) === rank(b.id) ? 0 : rank(a.id) - rank(b.id)));
    return matching.slice(0, MAX_COMMANDS).map((c) => ({
      id: c.id,
      label: c.label,
      note: c.group,
      keys: c.shortcut,
      run: () => {
        onExecuteCommand(c.id);
        return c.run();
      },
    }));
  });

  $effect(() => {
    const asked = wanted;
    if (asked === null) return;
    let stale = false;
    const timer = setTimeout(() => {
      onSearchHistory(asked).then(
        (result) => {
          if (!stale) found = result.items;
        },
        () => {
          if (!stale) found = [];
        },
      );
    }, SEARCH_DELAY_MS);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
  });

  $effect(() => {
    void entries;
    active = 0;
  });

  function run(entry: Entry | undefined) {
    if (!entry) return;
    void entry.run();
    onClose();
  }

  function onkeydown(e: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (step && entries.length > 0) {
      e.preventDefault();
      active = (active + step + entries.length) % entries.length;
      list?.children[active]?.scrollIntoView?.({ block: "nearest" });
    } else if (e.key === "Enter" && !e.isComposing) {
      e.preventDefault();
      run(link !== null && (e.ctrlKey || e.metaKey) ? entries[1] : entries[active]);
    }
  }
</script>

<div
  class="scrim"
  role="presentation"
  style:z-index={60 + openDialogs()}
  onpointerdown={(e) => {
    if (e.target === e.currentTarget) onClose();
  }}
>
  <div
    class="palette"
    role="dialog"
    aria-modal="true"
    aria-label="Command palette"
    tabindex="-1"
    use:focusTrap={{ onEscape: onClose }}
  >
    <div class="ask">
      <Icon name="search" size={16} />
      <input
        data-autofocus
        type="text"
        role="combobox"
        aria-label="Command palette input"
        aria-expanded="true"
        aria-controls={`${uid}-list`}
        aria-activedescendant={entries[active] && `${uid}-${active}`}
        autocomplete="off"
        spellcheck="false"
        placeholder="Type a command or a setting"
        bind:value={query}
        {onkeydown}
      />
    </div>

    <div class="list" bind:this={list} id={`${uid}-list`} role="listbox" aria-label="Results">
      {#each entries as entry, i (entry.id)}
        <!-- The keyboard stays in the field, so an entry takes no focus. -->
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div
          id={`${uid}-${i}`}
          class="entry"
          class:active={i === active}
          role="option"
          tabindex="-1"
          aria-selected={i === active}
          onpointermove={() => (active = i)}
          onclick={() => run(entry)}
        >
          {#if entry.row}<Icon name={fileIcon(entry.row)} size={16} />{/if}
          <span class="label ellipsis">{entry.label}</span>
          <span class="note ellipsis">{entry.note}</span>
          {#if entry.keys}<kbd>{keysHere(entry.keys)}</kbd>{/if}
        </div>
      {/each}
    </div>
    {#if entries.length === 0}
      <p class="none" role="status">
        {wanted === null ? "No command or setting like this." : "No downloads found."}
      </p>
    {/if}
    <p class="help"><kbd>/</kbd> searches all downloads. A link is added at once.</p>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding: 12vh var(--sp-4) var(--sp-4);
    background: var(--bg-overlay);
  }
  .palette {
    display: flex;
    flex-direction: column;
    width: min(580px, 100%);
    max-height: 100%;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-lg);
    background: var(--bg-surface);
    box-shadow: var(--shadow-dialog);
    font-size: var(--fs-sm);
    overflow: hidden;
  }
  .ask {
    display: flex;
    flex: none;
    align-items: center;
    gap: 10px;
    height: 46px;
    padding: 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
    color: var(--text-muted);
  }
  .ask:focus-within {
    border-bottom: 2px solid var(--focus-ring);
  }
  .ask input {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0;
    border: 0;
    background: transparent;
    color: var(--text-primary);
    font-size: var(--fs-md);
    /* The line below the field shows the focus. */
    outline: none;
  }
  .ask input::placeholder {
    color: var(--text-muted);
    opacity: 1;
  }
  .list {
    max-height: 396px;
    padding: 6px;
    overflow-y: auto;
  }
  .list:empty {
    display: none;
  }
  .entry {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    height: 32px;
    padding: 0 10px;
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .entry.active {
    background: var(--bg-selected);
  }
  .entry > :global(.icon) {
    flex: none;
    color: var(--text-muted);
  }
  .label {
    flex: 0 1 auto;
    font-weight: var(--fw-medium);
  }
  .note {
    flex: 1;
    color: var(--text-muted);
    font-size: var(--fs-xs);
  }
  .none {
    margin: 0;
    padding: var(--sp-4);
    color: var(--text-secondary);
  }
  .help {
    flex: none;
    margin: 0;
    padding: var(--sp-2) var(--sp-4);
    border-top: var(--hairline) solid var(--line-hairline);
    color: var(--text-muted);
    font-size: var(--fs-xs);
  }
</style>
