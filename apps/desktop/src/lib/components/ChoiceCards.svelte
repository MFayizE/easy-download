<script lang="ts" generics="T extends string">
  /** One of a few things, each with a sentence about it. */
  let {
    label,
    options,
    value = $bindable(),
  }: {
    label: string;
    options: readonly { value: T; label: string; hint: string }[];
    value: T;
  } = $props();

  const name = $props.id();
</script>

<fieldset>
  <legend class="sr-only">{label}</legend>
  {#each options as option (option.value)}
    <label class:on={value === option.value}>
      <input type="radio" {name} value={option.value} bind:group={value} />
      <span>
        <strong>{option.label}</strong>
        <span class="hint">{option.hint}</span>
      </span>
    </label>
  {/each}
</fieldset>

<style>
  fieldset {
    display: flex;
    flex-direction: column;
    gap: 6px;
    margin: 0;
    padding: 0;
    border: 0;
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding: 10px var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .on {
    border-color: var(--accent);
    background: var(--bg-selected);
  }
  strong {
    display: block;
    font-weight: var(--fw-semibold);
  }
</style>
