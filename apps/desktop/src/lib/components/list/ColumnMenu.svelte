<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import { ALL_COLUMNS, type ColumnId, type ColumnPref } from "../../types";
  import { moveColumn } from "../../windowCache";

  let {
    x,
    y,
    columns,
    shown,
    onChange,
    onClose,
  }: {
    x: number;
    y: number;
    columns: readonly ColumnPref[];
    /** The columns that have room now. */
    shown: readonly ColumnId[];
    onChange: (next: ColumnPref[]) => void;
    onClose: () => void;
  } = $props();

  let menu = $state<HTMLElement | null>(null);
  const label = (id: ColumnId) => ALL_COLUMNS.find((c) => c.id === id)?.label ?? id;
  const chosen = $derived(columns.filter((c) => c.id !== "select"));

  $effect(() => menu?.querySelector("input")?.focus());

  function shift(id: ColumnId, by: -1 | 1) {
    const to = columns[columns.findIndex((c) => c.id === id) + by];
    if (to && to.id !== "select") onChange(moveColumn([...columns], id, to.id));
  }
</script>

<svelte:window
  onpointerdown={(e) => {
    if (!menu?.contains(e.target as Node)) onClose();
  }}
/>

<div
  bind:this={menu}
  class="columns"
  role="dialog"
  tabindex="-1"
  aria-label="Columns"
  style:left={`${Math.min(x, window.innerWidth - 250)}px`}
  style:top={`${y}px`}
  onkeydown={(e) => {
    if (e.key !== "Escape") return;
    e.stopPropagation();
    onClose();
  }}
>
  {#each chosen as col (col.id)}
    <div class="line">
      <label class="check">
        <input
          type="checkbox"
          checked={col.visible}
          disabled={col.id === "filename"}
          onchange={() =>
            onChange(columns.map((c) => (c.id === col.id ? { ...c, visible: !c.visible } : c)))}
        />
        <span>
          {label(col.id)}
          {#if col.visible && !shown.includes(col.id)}<span class="hint">(no room now)</span>{/if}
        </span>
      </label>
      <button
        type="button"
        class="btn ghost icon-only small"
        aria-label={`Move ${label(col.id)} left`}
        onclick={() => shift(col.id, -1)}
      >
        <Icon name="chevron-left" size={16} />
      </button>
      <button
        type="button"
        class="btn ghost icon-only small"
        aria-label={`Move ${label(col.id)} right`}
        onclick={() => shift(col.id, 1)}
      >
        <Icon name="chevron-right" size={16} />
      </button>
    </div>
  {/each}
</div>

<style>
  .columns {
    position: fixed;
    z-index: 50;
    width: 240px;
    padding: 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 8px;
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
  }
  .line {
    display: flex;
    align-items: center;
    padding-left: 8px;
  }
  .check {
    flex: 1;
  }
</style>
