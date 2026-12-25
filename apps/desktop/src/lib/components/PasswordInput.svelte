<script lang="ts">
  import Icon from "../brand/Icon.svelte";

  /** For a password that is used once. Whoever types it can look at it. */
  let {
    id,
    label,
    value = $bindable(),
    placeholder,
    describedBy,
  }: {
    id?: string;
    /** For screen readers, when no `<label>` stands beside it. */
    label?: string;
    value: string;
    placeholder?: string;
    describedBy?: string | undefined;
  } = $props();

  let shown = $state(false);
</script>

<div class="inline">
  <input
    {id}
    type={shown ? "text" : "password"}
    aria-label={label}
    aria-describedby={describedBy}
    {placeholder}
    {value}
    oninput={(e) => (value = e.currentTarget.value)}
    autocomplete="off"
    autocapitalize="off"
    spellcheck="false"
  />
  <button
    type="button"
    class="btn icon-only"
    aria-label="Show the password"
    title="Show the password"
    aria-pressed={shown}
    onclick={() => (shown = !shown)}
  >
    <Icon name="eye" size={16} />
  </button>
</div>

<style>
  .inline {
    min-width: 0;
  }
  input {
    min-width: 0;
  }
</style>
