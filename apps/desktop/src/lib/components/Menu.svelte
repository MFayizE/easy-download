<script lang="ts" module>
  import type { IconName } from "../brand/icons";

  export interface MenuItem {
    label: string;
    icon?: IconName;
    run: () => void;
    danger?: boolean;
    /** Set for one of several values: whether it is the chosen one. */
    checked?: boolean;
    /** Starts a new group. */
    first?: boolean;
  }
</script>

<script lang="ts">
  import { onMount } from "svelte";
  import Icon from "../brand/Icon.svelte";

  let {
    x,
    y,
    label,
    items,
    above = false,
    onClose,
  }: {
    x: number;
    y: number;
    label: string;
    items: readonly MenuItem[];
    /** Stands on the point instead of hanging from it. */
    above?: boolean;
    onClose: () => void;
  } = $props();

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
        top: fit(above ? y - height : y, height, window.innerHeight),
      };
      const chosen = menu.querySelector<HTMLElement>('[aria-checked="true"]');
      (chosen ?? menu.querySelector("button"))?.focus();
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

<svelte:window
  onpointerdown={(e) => {
    if (!menu?.contains(e.target as Node)) onClose();
  }}
/>

<div
  bind:this={menu}
  class="menu"
  role="menu"
  tabindex="-1"
  aria-label={label}
  style:left={`${place.left}px`}
  style:top={`${place.top}px`}
  {onkeydown}
  oncontextmenu={(e) => e.preventDefault()}
>
  {#each items as item, i (item.label)}
    {#if item.first && i > 0}<hr />{/if}
    <button
      type="button"
      role={item.checked === undefined ? "menuitem" : "menuitemradio"}
      aria-checked={item.checked}
      tabindex="-1"
      class:danger={item.danger}
      onclick={(e) => {
        e.stopPropagation();
        onClose();
        item.run();
      }}
    >
      <span class="mark">
        {#if item.checked}<Icon name="check" size={16} />{:else if item.icon}<Icon
            name={item.icon}
            size={16}
          />{/if}
      </span>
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
    min-width: 190px;
    max-height: calc(100vh - 8px);
    padding: 5px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 8px;
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    color: var(--text-primary);
    overflow-y: auto;
    /* Also when it belongs to the dark deck. */
    --focus-ring: var(--accent);
  }
  button {
    display: flex;
    flex: none;
    align-items: center;
    gap: 10px;
    min-height: max(28px, var(--control-h-small));
    padding: 0 12px 0 8px;
    border: 0;
    border-radius: var(--radius-sm);
    background: transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    text-align: left;
    white-space: nowrap;
    cursor: pointer;
  }
  .mark {
    display: flex;
    width: 16px;
    color: var(--text-muted);
  }
  [aria-checked="true"] .mark {
    color: var(--accent);
  }
  button:is(:hover, :focus-visible) {
    background: var(--bg-hover);
  }
  button:focus-visible {
    outline-offset: -2px;
  }
  .danger,
  .danger .mark {
    color: var(--status-danger);
  }
  .danger:is(:hover, :focus-visible) {
    background: var(--status-danger-bg);
  }
  hr {
    flex: none;
    width: 100%;
    margin: 5px 0;
    border: 0;
    border-top: var(--hairline) solid var(--line-hairline);
  }
</style>
