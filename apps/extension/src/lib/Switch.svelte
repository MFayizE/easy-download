<script lang="ts">
  let {
    id,
    label,
    checked,
    disabled = false,
    onToggle,
  }: { id: string; label: string; checked: boolean; disabled?: boolean; onToggle: () => void } = $props();
</script>

<div class="row">
  <label class="ellipsis" id={`${id}-label`} for={id} title={label}>{label}</label>
  <button {id} type="button" role="switch" aria-checked={checked} aria-labelledby={`${id}-label`} class="switch" {disabled} onclick={onToggle}>
    <span class="track"><span class="thumb"></span></span>
  </button>
</div>

<style>
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  label {
    flex: 1;
    min-width: 0;
    line-height: 28px;
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  /* The button is larger than the track, so that it is easy to hit. */
  .switch {
    display: inline-flex;
    flex: none;
    align-items: center;
    justify-content: center;
    width: 44px;
    height: 28px;
    padding: 0;
    border: 0;
    border-radius: 14px;
    background: none;
    cursor: pointer;
  }
  .switch:focus-visible {
    outline-offset: -2px;
  }
  .switch:disabled {
    opacity: 0.55;
    cursor: default;
  }
  .track {
    width: 36px;
    height: 20px;
    padding: 2px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: 10px;
    background: var(--bg-subtle);
    transition:
      background-color var(--t-ui),
      border-color var(--t-ui);
  }
  .thumb {
    display: block;
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: var(--line-strong);
    transition: transform var(--t-ui);
  }
  .switch[aria-checked="true"] .track {
    border-color: var(--accent);
    background: var(--accent);
  }
  .switch[aria-checked="true"] .thumb {
    background: var(--on-accent);
    transform: translateX(16px);
  }
  @media (prefers-reduced-motion: reduce) {
    .track,
    .thumb {
      transition: none;
    }
  }
  /* The place of the thumb shows the state too, so it never depends on colour alone. */
  @media (forced-colors: active) {
    .track {
      border-color: ButtonText;
      background: ButtonFace;
      forced-color-adjust: none;
    }
    .thumb {
      background: ButtonText;
    }
    .switch[aria-checked="true"] .track {
      border-color: Highlight;
      background: Highlight;
    }
    .switch[aria-checked="true"] .thumb {
      background: HighlightText;
    }
  }
</style>
