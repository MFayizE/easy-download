<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "../brand/Icon.svelte";
  import type { IconName } from "../brand/icons";
  import type { RowActions } from "../rowActions";
  import {
    canCancel,
    canHandOff,
    canOpen,
    canPause,
    canRefresh,
    canRelink,
    canResume,
  } from "../rowState";
  import type { DownloadRow } from "../types";

  let {
    x,
    y,
    rows,
    ids,
    actions,
    onClose,
  }: {
    x: number;
    y: number;
    /** The selected downloads that are in memory. */
    rows: DownloadRow[];
    /** All selected downloads. */
    ids: string[];
    actions: RowActions;
    onClose: () => void;
  } = $props();

  /** More windows than this at once would only be a mistake. */
  const MAX_OPEN = 10;

  interface Item {
    label: string;
    icon: IconName;
    run: () => void;
    danger?: boolean;
    /** Starts a new group. */
    first?: boolean;
  }

  const several = $derived(ids.length > 1);
  const metered = $derived(rows.every((r) => r.pauseReason === "metered"));

  const items = $derived.by((): Item[] => {
    const only = several ? undefined : rows[0];
    const idsOf = (can: (r: DownloadRow) => boolean) => rows.filter(can).map((r) => r.id);
    const count = (n: number) => (several ? ` ${n}` : "");
    const openable = idsOf(canOpen);
    const resumable = idsOf(canResume);
    const pausable = idsOf(canPause);
    const sendable = rows.filter(canHandOff);
    const cancellable = idsOf(canCancel);
    const list: (Item | false | undefined)[] = [
      openable.length > 0 &&
        openable.length <= MAX_OPEN && {
          label: `Open${count(openable.length)}`,
          icon: "external",
          run: () => openable.forEach((id) => actions.open(id)),
        },
      openable.length > 0 &&
        openable.length <= MAX_OPEN && {
          label: "Show in folder",
          icon: "folder",
          run: () => openable.forEach((id) => actions.reveal(id)),
        },
      resumable.length > 0 && {
        label: metered ? "Resume anyway" : `Resume${count(resumable.length)}`,
        icon: "play",
        first: true,
        run: () => actions.resume(resumable),
      },
      pausable.length > 0 && {
        label: `Pause${count(pausable.length)}`,
        icon: "pause",
        first: resumable.length === 0,
        run: () => actions.pause(pausable),
      },
      only &&
        canRefresh(only) && {
          label: "Smart Refresh…",
          icon: "refresh",
          run: () => actions.refresh(only),
        },
      only &&
        canRelink(only) && { label: "Relink…", icon: "link", run: () => actions.relink(only) },
      sendable.length > 0 && {
        label: `Hand off${count(sendable.length)}…`,
        icon: "server",
        run: () => actions.handOff(sendable),
      },
      rows.length > 0 && {
        label: several ? `Copy ${rows.length} URLs` : "Copy URL",
        icon: "copy",
        first: true,
        run: () => actions.copyUrls(rows),
      },
      cancellable.length > 0 && {
        label: several ? `Cancel ${cancellable.length}` : "Cancel download",
        icon: "ban",
        run: () => actions.cancel(cancellable),
      },
      {
        label: "Remove from list",
        icon: "trash",
        danger: true,
        first: true,
        run: () => actions.remove(ids, false),
      },
      {
        label: several ? `Delete ${ids.length} files…` : "Delete file…",
        icon: "trash",
        danger: true,
        run: () => actions.remove(ids, true),
      },
    ];
    return list.filter((item): item is Item => !!item);
  });

  let menu = $state<HTMLElement | null>(null);
  let place = $state({ left: 0, top: 0 });

  onMount(() => {
    const before = document.activeElement as HTMLElement | null;
    if (menu) {
      const { width, height } = menu.getBoundingClientRect();
      const fit = (at: number, size: number, room: number) =>
        Math.max(4, Math.min(at, room - size - 4));
      place = {
        left: fit(x, width, window.innerWidth),
        top: fit(y, height, window.innerHeight),
      };
      menu.querySelector("button")?.focus();
    }
    return () => {
      // Not when a dialog that the menu opened has the focus.
      if (!document.activeElement || document.activeElement === document.body) before?.focus();
    };
  });

  function onkeydown(e: KeyboardEvent) {
    const buttons = [...(menu?.querySelectorAll("button") ?? [])];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next: Record<string, number> = {
      ArrowDown: at + 1,
      ArrowUp: at - 1,
      Home: 0,
      End: -1,
    };
    const to = next[e.key];
    if (to !== undefined) {
      buttons.at(to % buttons.length)?.focus();
    } else if (e.key === "Escape" || e.key === "Tab") {
      onClose();
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  }
</script>

<div
  bind:this={menu}
  class="menu"
  role="menu"
  tabindex="-1"
  aria-label={several ? `Actions for ${ids.length} downloads` : "Actions"}
  style:left={`${place.left}px`}
  style:top={`${place.top}px`}
  {onkeydown}
  oncontextmenu={(e) => e.preventDefault()}
>
  {#each items as item, i (item.label)}
    {#if item.first && i > 0}<hr />{/if}
    <button
      type="button"
      role="menuitem"
      tabindex="-1"
      class:danger={item.danger}
      onclick={(e) => {
        e.stopPropagation();
        onClose();
        item.run();
      }}
    >
      <Icon name={item.icon} size={16} />
      <span>{item.label}</span>
    </button>
  {/each}
</div>

<style>
  .menu {
    position: fixed;
    z-index: 50;
    display: flex;
    flex-direction: column;
    min-width: 200px;
    padding: var(--sp-1);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
  }
  button {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 28px;
    padding: 0 var(--sp-2);
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    font-size: var(--fs-sm);
    text-align: left;
    cursor: pointer;
  }
  button:hover,
  button:focus-visible {
    background: var(--bg-hover);
  }
  button:focus-visible {
    outline-offset: -2px;
  }
  .danger {
    color: var(--status-danger);
  }
  hr {
    width: 100%;
    margin: var(--sp-1) 0;
    border: 0;
    border-top: var(--hairline) solid var(--line-hairline);
  }
</style>
