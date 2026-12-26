<script lang="ts">
  import { untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { api } from "../../ipc";
  import { bpsOf, BYTES_PER_MB } from "../../speedLimit";
  import type { DownloadRow } from "../../types";
  import Dialog from "../Dialog.svelte";

  let {
    rows,
    onSaved,
    onClose,
  }: { rows: DownloadRow[]; onSaved: () => void; onClose: () => void } = $props();

  let limitMb = $state<number | null>(
    untrack(() => (rows[0]?.maxBps ? rows[0].maxBps / BYTES_PER_MB : null)),
  );
  let error = $state<string | null>(null);

  async function submit() {
    error = null;
    try {
      for (const { id } of rows) await api.changeDownload(id, { maxBps: bpsOf(limitMb) ?? 0 });
      onClose();
    } catch (err) {
      error = messageOf(err, "The limit could not be set.");
    }
    onSaved();
  }
</script>

<Dialog
  title={rows.length > 1 ? `Speed of ${rows.length} downloads` : "Speed of this download"}
  subtitle={rows.length > 1 ? undefined : rows[0]?.filename}
  width={420}
  {onClose}
  onSubmit={() => void submit()}
>
  <label class="field">
    <span>{rows.length > 1 ? "Speed limit for each in MB/s" : "Speed limit in MB/s"}</span>
    <input type="number" min="0" step="any" data-autofocus bind:value={limitMb} placeholder="No limit" />
  </label>
  <p class="hint">The limits of the queue and of the settings count as well. The lowest one wins.</p>
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary">Save</button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
