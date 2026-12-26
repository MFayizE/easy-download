<script lang="ts">
  import { untrack } from "svelte";
  import { UNTIL_STOPPED } from "../torrents";

  /** How much of a torrent goes to others, as a multiple of its size. */
  let { ratio = $bindable(0) }: { ratio?: number } = $props();
  const uid = $props.id();

  // The command line can set any number.
  const now = untrack(() => ratio);
  const choices = [...new Set([0, 1, 2, now, UNTIL_STOPPED])].sort((a, b) => a - b);
  const labelOf = (times: number) =>
    times === 0
      ? "Nothing"
      : times === 1
        ? "As much as its size"
        : times === UNTIL_STOPPED
          ? "All they want, until I stop it"
          : `${times} times its size`;
</script>

<div class="field">
  <label for={uid}>Share with others</label>
  <select id={uid} aria-describedby={`${uid}-hint`} bind:value={ratio}>
    {#each choices as times (times)}<option value={times}>{labelOf(times)}</option>{/each}
  </select>
  <span id={`${uid}-hint`} class="hint">
    {ratio === 0
      ? "No part of it is uploaded."
      : "Others load it from this computer, also after it is complete, while Downdeck runs."}
  </span>
</div>
