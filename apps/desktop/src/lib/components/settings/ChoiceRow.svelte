<script lang="ts" generics="T extends string">
  /** A few values side by side, of which one is chosen. It acts at once. */
  let {
    id,
    label,
    options,
    value,
    onChange,
  }: {
    id?: string;
    label: string;
    options: readonly { value: T; label: string }[];
    value: T;
    onChange: (value: T) => void;
  } = $props();

  function onkeydown(e: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step) return;
    e.preventDefault();
    const at = options.findIndex((o) => o.value === value);
    const next = options.at((at + step) % options.length);
    if (!next) return;
    onChange(next.value);
    const buttons = (e.currentTarget as HTMLElement).querySelectorAll("button");
    buttons[options.indexOf(next)]?.focus();
  }
</script>

<div class="setting" {id}>
  <strong>{label}</strong>
  <div class="segmented" role="radiogroup" aria-label={label} tabindex="-1" {onkeydown}>
    {#each options as option (option.value)}
      <button
        type="button"
        role="radio"
        aria-checked={value === option.value}
        tabindex={value === option.value ? 0 : -1}
        onclick={() => onChange(option.value)}
      >
        {option.label}
      </button>
    {/each}
  </div>
</div>
