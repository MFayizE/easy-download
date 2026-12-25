<script lang="ts">
  let {
    id,
    label,
    hint,
    checked,
    disabled = false,
    onChange,
  }: {
    id?: string;
    label: string;
    hint?: string;
    checked: boolean;
    disabled?: boolean;
    /** Acts at once. The switch goes back by itself when `checked` does not follow. */
    onChange: (on: boolean) => unknown;
  } = $props();

  const uid = $props.id();
</script>

<label class="setting" {id}>
  <span>
    <strong>{label}</strong>
    {#if hint}<span class="hint" id={`${uid}-hint`}>{hint}</span>{/if}
  </span>
  <input
    type="checkbox"
    role="switch"
    class="switch"
    aria-label={label}
    aria-describedby={hint ? `${uid}-hint` : undefined}
    {checked}
    {disabled}
    onchange={async (e) => {
      const box = e.currentTarget;
      await onChange(box.checked);
      box.checked = checked;
    }}
  />
</label>
