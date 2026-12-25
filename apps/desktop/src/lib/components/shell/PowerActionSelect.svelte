<script lang="ts">
  import type { SessionPowerAction } from "../../types";

  let {
    value,
    onChange,
  }: { value: SessionPowerAction; onChange: (action: SessionPowerAction) => void } = $props();
</script>

<select
  class="input"
  aria-label="When all downloads are done"
  {value}
  onchange={(e) => onChange(e.currentTarget.value as SessionPowerAction)}
>
  <option value="none">Do nothing</option>
  <option value="sleep">Sleep</option>
  <option value="shutdown">Shut down</option>
</select>
