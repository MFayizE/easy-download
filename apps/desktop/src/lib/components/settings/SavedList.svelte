<script lang="ts" generics="T extends { id: string }">
  import type { Snippet } from "svelte";

  /** What was saved in a section of the settings, each with a button that removes it. */
  let {
    items,
    nameOf,
    disabled,
    onRemove,
    children,
    extra,
  }: {
    items: readonly T[];
    nameOf: (item: T) => string;
    disabled: boolean;
    onRemove: (item: T) => unknown;
    /** What stands below the name. */
    children?: Snippet<[T]>;
    /** More buttons. */
    extra?: Snippet<[T]>;
  } = $props();
</script>

{#if items.length > 0}
  <ul>
    {#each items as item (item.id)}
      <li>
        <div class="about">
          <strong>{nameOf(item)}</strong>
          {@render children?.(item)}
        </div>
        {@render extra?.(item)}
        <button
          type="button"
          class="btn small"
          {disabled}
          aria-label={`Remove ${nameOf(item)}`}
          onclick={() => void onRemove(item)}
        >
          Remove
        </button>
      </li>
    {/each}
  </ul>
{/if}

<style>
  ul {
    margin: 0;
    padding: 0;
    border-top: var(--hairline) solid var(--line-hairline);
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 46px;
    padding: var(--sp-1) 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  strong {
    font-weight: var(--fw-semibold);
  }
</style>
