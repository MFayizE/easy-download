<script lang="ts" module>
  import type { IconName } from "../brand/icons";

  export interface MenuItem {
    label: string;
    icon: IconName;
    run: () => void;
    danger?: boolean;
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
    onClose,
  }: {
    x: number;
    y: number;
    label: string;
    items: readonly MenuItem[];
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
