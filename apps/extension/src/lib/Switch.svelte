<script lang="ts">
  /** A switch acts at once. It shows what is true, not what was clicked: the page changes it when the work is done. */
  let {
    id,
    label,
    checked,
    disabled = false,
    onToggle,
  }: { id: string; label: string; checked: boolean; disabled?: boolean; onToggle: () => void } = $props();
</script>

<label class="setting" for={id} title={label}>
  <span class="ellipsis">{label}</span>
  <input
    {id}
    type="checkbox"
    role="switch"
    class="switch"
    {checked}
    {disabled}
    onclick={(e) => {
      e.preventDefault();
      onToggle();
    }}
  />
</label>

<style>
  .setting {
    min-height: 32px;
    font-weight: var(--fw-medium);
  }
</style>
