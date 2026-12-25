<script lang="ts">
  import BrandMark from "../brand/BrandMark.svelte";
  import Icon from "../brand/Icon.svelte";
  import type { SetupHint } from "../browsers";

  let {
    firstRun,
    setup,
    onAdd,
    onConnectBrowser,
    onChooseFolder,
    onSetupMedia,
    onDismiss,
  }: {
    /** Shows the card with the first steps. */
    firstRun: boolean;
    /** How far the browsers are. `null` until it is known. */
    setup: SetupHint | null;
    onAdd: () => void;
    onConnectBrowser: () => void;
    onChooseFolder: () => void;
    onSetupMedia?: () => void;
    onDismiss: () => void;
  } = $props();
</script>

<div class="empty">
  <div class="hero">
    <div class="emblem">
      <BrandMark size={44} />
    </div>
    <h2>Your deck is empty</h2>
    <p>
      Drop a link anywhere, paste with <kbd>Ctrl+V</kbd>, or open commands with <kbd>Ctrl+K</kbd>.
    </p>
    <button type="button" class="btn primary cta" data-focus-fallback onclick={onAdd}>
      <Icon name="plus" size={16} />
      <span>Add download</span>
    </button>
  </div>

  {#if firstRun}
    <section class="panel" aria-label="First steps">
      <div class="head">
        <h3>Get started</h3>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label="Dismiss first steps"
          onclick={onDismiss}
        >
          <Icon name="close" size={16} />
        </button>
      </div>
      <div class="steps">
        <button type="button" class="step" onclick={onConnectBrowser}>
          <span class="step-icon" class:done={setup?.done}>
            <Icon name={setup?.done ? "check-circle" : "globe"} size={16} />
          </span>
          <span class="step-copy">
            <strong>{setup?.title ?? "Connect your browser"}</strong>
            <span class="hint">{setup?.text ?? "Capture links and videos directly from Chrome, Edge, or Firefox."}</span>
          </span>
          <Icon name="chevron-right" size={16} />
        </button>
        <button type="button" class="step" onclick={onChooseFolder}>
          <span class="step-icon">
            <Icon name="folder" size={16} />
          </span>
          <span class="step-copy">
            <strong>Choose default folder</strong>
            <span class="hint">Set where new downloads land unless a routing rule says otherwise.</span>
          </span>
          <Icon name="chevron-right" size={16} />
        </button>
        {#if onSetupMedia}
          <button type="button" class="step" onclick={onSetupMedia}>
            <span class="step-icon">
              <Icon name="video" size={16} />
            </span>
            <span class="step-copy">
              <strong>Enable YouTube & video downloads</strong>
              <span class="hint">Install verified yt-dlp & FFmpeg tools in one click for 4K/HD quality selection.</span>
            </span>
            <Icon name="chevron-right" size={16} />
          </button>
        {/if}
      </div>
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
    gap: var(--sp-5);
    min-height: 0;
    padding: var(--sp-5) var(--sp-4);
    background: var(--bg-surface);
    overflow-y: auto;
  }
  .hero {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: var(--sp-2);
    max-width: 420px;
  }
  .emblem {
    display: grid;
    place-items: center;
    width: 76px;
    height: 76px;
    margin-bottom: var(--sp-1);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-lg);
    background: var(--bg-app);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-bold);
    letter-spacing: -0.02em;
    line-height: 28px;
    color: var(--text-primary);
  }
  p {
    margin: 0 0 var(--sp-2);
    color: var(--text-secondary);
    line-height: 1.5;
  }
  .cta {
    height: 36px;
    padding: 0 18px;
    font-size: var(--fs-md);
  }
  .panel {
    width: min(440px, 100%);
    background: var(--bg-app);
    gap: var(--sp-2);
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h3 {
    margin: 0;
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
  }
  .steps {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .step {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 10px 12px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    text-align: left;
    cursor: pointer;
    transition:
      background-color var(--t-fast) ease,
      border-color var(--t-fast) ease;
  }
  .step:hover {
    background: var(--bg-hover);
    border-color: var(--line-control);
  }
  .step-icon {
    display: grid;
    place-items: center;
    flex: none;
    width: 32px;
    height: 32px;
    border-radius: var(--radius-sm);
    background: var(--accent-subtle);
    color: var(--accent);
  }
  .step-icon.done {
    background: var(--status-success-bg);
    color: var(--status-success);
  }
  .step-copy {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .step-copy strong {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
</style>
