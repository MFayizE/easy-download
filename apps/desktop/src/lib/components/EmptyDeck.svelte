<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import type { SetupHint } from "../browsers";

  let {
    firstRun,
    setup,
    onAdd,
    onConnectBrowser,
    onChooseFolder,
    onDismiss,
  }: {
    /** Shows the card with the first steps. */
    firstRun: boolean;
    /** How far the browsers are. `null` until it is known. */
    setup: SetupHint | null;
    onAdd: () => void;
    onConnectBrowser: () => void;
    onChooseFolder: () => void;
    onDismiss: () => void;
  } = $props();
</script>

<div class="empty">
  <svg width="168" height="132" viewBox="0 0 168 132" aria-hidden="true">
    <path class="card" d="M84 58l58 26-58 26-58-26z" />
    <path class="card" d="M84 42l58 26-58 26-58-26z" />
    <path class="card top" d="M84 26l58 26-58 26-58-26z" />
    <path class="arrow" d="M84 6v44M70 37l14 14 14-14" />
    <path class="base" d="M44 126h80" />
  </svg>

  <h2>Your deck is empty</h2>
  <p>Paste a link with <kbd>Ctrl+V</kbd>, or add one here.</p>
  <button type="button" class="btn primary" data-focus-fallback onclick={onAdd}>
    <Icon name="plus" size={16} />
    <span>Add download</span>
  </button>

  {#if firstRun}
    <section class="panel" aria-label="First steps">
      <div class="head">
        <h3>First steps</h3>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Dismiss first steps"
          onclick={onDismiss}
        >
          <Icon name="close" size={16} />
        </button>
      </div>
      <button type="button" class="step" onclick={onConnectBrowser}>
        <Icon name={setup?.done ? "check-circle" : "globe"} />
        <span>
          <strong>{setup?.title ?? "Connect your browser"}</strong>
          <span class="hint">{setup?.text ?? "Send downloads from your browser to Downdeck."}</span>
        </span>
        <Icon name="chevron-right" size={16} />
      </button>
      <button type="button" class="step" onclick={onChooseFolder}>
        <Icon name="folder" />
        <span>
          <strong>Choose default folder</strong>
          <span class="hint">Where new downloads go, if no rule says otherwise.</span>
        </span>
        <Icon name="chevron-right" size={16} />
      </button>
    </section>
  {/if}
</div>

<style>
  .empty {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: center;
    justify-content: safe center;
    gap: var(--sp-2);
    min-height: 0;
    padding: var(--sp-5) var(--sp-4);
    background: var(--bg-surface);
    overflow-y: auto;
  }
  svg {
    flex-shrink: 0;
  }
  svg path {
    fill: none;
    stroke-width: 3;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  svg .card {
    fill: var(--bg-surface);
    stroke: var(--line-hairline);
  }
  svg .top {
    fill: var(--bg-subtle);
    stroke: var(--line-strong);
  }
  svg .arrow {
    stroke: var(--accent);
    stroke-width: 5;
  }
  svg .base {
    stroke: var(--line-strong);
  }
  h2 {
    margin: var(--sp-2) 0 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-semibold);
    line-height: 24px;
  }
  p {
    margin: 0 0 var(--sp-2);
    color: var(--text-secondary);
  }
  .panel {
    width: min(420px, 100%);
    margin-top: var(--sp-4);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h3 {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .step {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: var(--sp-2) var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    text-align: left;
    cursor: pointer;
  }
  .step:hover {
    background: var(--bg-hover);
  }
  .step > span {
    display: flex;
    flex: 1;
    flex-direction: column;
  }
</style>
