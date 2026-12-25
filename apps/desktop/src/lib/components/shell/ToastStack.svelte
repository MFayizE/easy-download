<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import type { IconName } from "../../brand/icons";
  import type { Deck } from "../../deck.svelte";
  import type { Notices, Tone } from "../../notices.svelte";

  let {
    deck,
    notices,
    clipboardUrl,
    offsetPx = 0,
    onAddClipboardUrl,
    onDismissClipboardUrl,
  }: {
    deck: Deck;
    notices: Notices;
    clipboardUrl: string | null;
    /** Height of what covers the bottom of the list. */
    offsetPx?: number;
    onAddClipboardUrl: () => void;
    onDismissClipboardUrl: () => void;
  } = $props();

  const ICONS: Record<Tone, IconName> = { info: "info", ok: "check-circle", err: "alert" };
</script>

<!-- One column for every message, so that none can cover another. -->
<div class="toasts" role="status" style:bottom={`${offsetPx + 12}px`}>
  {#each notices.toasts as t (t.id)}
    <div class={`toast ${t.tone}`}>
      <span class="tone"><Icon name={ICONS[t.tone]} size={16} /></span>
      <span class="text">{t.message}</span>
      {#if t.action}
        {@const { label, run } = t.action}
        <button
          type="button"
          class="btn small"
          onclick={() => {
            notices.dismiss(t.id);
            run();
          }}
        >
          {label}
        </button>
      {/if}
      <button
        type="button"
        class="btn ghost icon-only small"
        aria-label="Dismiss message"
        onclick={() => notices.dismiss(t.id)}
      >
        <Icon name="close" size={16} />
      </button>
    </div>
  {/each}

  {#if clipboardUrl}
    <div class="toast">
      <span class="tone"><Icon name="clipboard" size={16} /></span>
      <span class="text">
        Download the copied link?
        <span class="link ellipsis" title={clipboardUrl}>{clipboardUrl}</span>
      </span>
      <button type="button" class="btn primary small" onclick={onAddClipboardUrl}>Add</button>
      <button type="button" class="btn small" onclick={onDismissClipboardUrl}>Dismiss</button>
    </div>
  {/if}

  {#if deck.meteredOffer}
    <div class="toast">
      <span class="tone"><Icon name="metered" size={16} /></span>
      <span class="text">This connection is metered. Pause downloads on metered connections?</span>
      <button
        type="button"
        class="btn primary small"
        onclick={() => void deck.acceptMeteredPause()}
      >
        Pause on metered
      </button>
      <button type="button" class="btn small" onclick={() => (deck.meteredOffer = false)}>
        No, thanks
      </button>
    </div>
  {/if}

  {#if deck.undo}
    <div class="toast">
      <span class="tone"><Icon name="trash" size={16} /></span>
      <span class="text">{deck.undo.message}</span>
      <button type="button" class="btn ghost small undo" onclick={() => deck.undoRemoval()}>Undo</button>
    </div>
  {/if}
</div>

<style>
  .toasts {
    position: absolute;
    right: var(--sp-3);
    z-index: 40;
    display: flex;
    flex-direction: column;
    align-items: flex-end;
    gap: var(--sp-2);
    max-width: min(440px, calc(100% - 2 * var(--sp-3)));
    pointer-events: none;
  }
  .toast {
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: 100%;
    min-height: 40px;
    padding: 6px 8px 6px var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 8px;
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    font-size: var(--fs-sm);
    pointer-events: auto;
  }
  .tone {
    display: flex;
    color: var(--status-info);
  }
  .ok .tone {
    color: var(--status-success);
  }
  .err .tone {
    color: var(--status-danger);
  }
  .undo {
    color: var(--accent);
  }
  .text {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .link {
    display: block;
    color: var(--text-secondary);
    font-size: var(--fs-xs);
  }
</style>
