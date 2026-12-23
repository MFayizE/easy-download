<script lang="ts">
  import type { Snippet } from "svelte";
  import Icon from "../brand/Icon.svelte";
  import { focusTrap, openDialogs } from "../focusTrap";

  let {
    title,
    subtitle,
    role = "dialog",
    width = 480,
    describedBy,
    flush = false,
    closeOnScrim = true,
    onClose,
    onEscape = onClose,
    children,
  }: {
    title: string;
    subtitle?: string | undefined;
    role?: "dialog" | "alertdialog";
    width?: number;
    describedBy?: string | undefined;
    /** Content without padding, for a dialog with its own layout. */
    flush?: boolean;
    closeOnScrim?: boolean;
    /** `Escape`, the close button and the area around the dialog. */
    onClose: () => void;
    /** For a dialog with something to close first, such as a search. */
    onEscape?: () => void;
    children: Snippet;
  } = $props();

  const id = $props.id();
  // The dialog that was opened last lies on top, wherever it stands in the document.
  const layer = 60 + openDialogs();
  let pressedOutside = false;
</script>

<div
  class="scrim"
  role="presentation"
  style:z-index={layer}
  onpointerdown={(e) => (pressedOutside = e.target === e.currentTarget)}
  onclick={(e) => {
    // Not when text was marked in the dialog and the button was released outside.
    if (closeOnScrim && pressedOutside && e.target === e.currentTarget) onClose();
  }}
>
  <div
    class="dialog"
    {role}
    aria-modal="true"
    aria-labelledby={`${id}-title`}
    aria-describedby={describedBy}
    tabindex="-1"
    style:width={`min(${width}px, 94vw)`}
    use:focusTrap={{ onEscape }}
  >
    <div class="head">
      <div class="titles">
        <h2 id={`${id}-title`}>{title}</h2>
        {#if subtitle}<p class="hint ellipsis" title={subtitle}>{subtitle}</p>{/if}
      </div>
      <button type="button" class="btn ghost icon-only small" aria-label="Close" onclick={onClose}>
        <Icon name="close" size={16} />
      </button>
    </div>
    <div class="content" class:flush>
      {@render children()}
    </div>
  </div>
</div>

<style>
  .scrim {
    position: fixed;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    background: var(--bg-overlay);
  }
  .dialog {
    display: flex;
    flex-direction: column;
    max-height: 90vh;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    background: var(--bg-surface);
    box-shadow: var(--shadow-popover);
    color: var(--text-primary);
    font-size: var(--fs-sm);
    overflow: hidden;
  }
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-3) var(--sp-3) var(--sp-3) var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .titles {
    min-width: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
    line-height: 24px;
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-height: 0;
    padding: var(--sp-4);
    overflow-y: auto;
  }
  .content.flush {
    gap: 0;
    padding: 0;
    overflow: hidden;
  }
</style>
