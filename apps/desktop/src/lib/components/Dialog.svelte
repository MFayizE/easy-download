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
    onSubmit,
    children,
    footer,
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
    /** Makes a form of the content and the footer. */
    onSubmit?: () => void;
    children: Snippet;
    /** Buttons that stay in view while the content scrolls. */
    footer?: Snippet;
  } = $props();

  const id = $props.id();
  // The dialog that was opened last lies on top, wherever it stands in the document.
  const layer = 60 + openDialogs();
  let pressedOutside = false;
</script>

{#snippet parts()}
  <div class="content" class:flush>{@render children()}</div>
  {#if footer}<div class="footer">{@render footer()}</div>{/if}
{/snippet}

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
    style:width={`min(${width}px, 100%)`}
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
    {#if onSubmit}
      <form
        class="frame"
        onsubmit={(e) => {
          e.preventDefault();
          onSubmit();
        }}
      >
        {@render parts()}
      </form>
    {:else}
      <div class="frame">{@render parts()}</div>
    {/if}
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
    padding: var(--sp-4);
    animation: appear var(--t-ui) ease-out;
  }
  @keyframes appear {
    from {
      opacity: 0;
    }
  }
  .dialog,
  .frame {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .dialog {
    max-height: 100%;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-lg);
    background: var(--bg-surface);
    box-shadow: var(--shadow-dialog);
    color: var(--text-primary);
    font-size: var(--fs-sm);
    line-height: 1.5;
    overflow: hidden;
  }
  .head {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-3);
    padding: var(--sp-3) var(--sp-3) var(--sp-3) 20px;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .titles {
    min-width: 0;
  }
  h2 {
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: var(--fw-bold);
    letter-spacing: -0.01em;
    line-height: 22px;
  }
  .content {
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    min-height: 0;
    padding: var(--sp-4) 20px 20px;
    overflow-y: auto;
  }
  .content.flush {
    gap: 0;
    padding: 0;
    overflow: hidden;
  }
  .footer {
    display: flex;
    flex: none;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-2);
    padding: var(--sp-3) 20px;
    border-top: var(--hairline) solid var(--line-hairline);
  }
</style>
