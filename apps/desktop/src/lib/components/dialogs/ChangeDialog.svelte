<script lang="ts">
  import { untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { api } from "../../ipc";
  import { bpsOf, BYTES_PER_MB } from "../../speedLimit";
  import { ratioOf } from "../../torrents";
  import type { DownloadRow } from "../../types";
  import Dialog from "../Dialog.svelte";
  import ShareChoice from "../ShareChoice.svelte";

  /** The speed limit of downloads, or how much of torrents goes to others. */
  let {
    rows,
    share = false,
    onSaved,
    onClose,
  }: {
    rows: DownloadRow[];
    share?: boolean;
    onSaved: () => void;
    onClose: () => void;
  } = $props();

  let limitMb = $state<number | null>(
    untrack(() => (rows[0]?.maxBps ? rows[0].maxBps / BYTES_PER_MB : null)),
  );
  let ratio = $state(untrack(() => (rows[0] ? ratioOf(rows[0]) : 0)));
  let error = $state<string | null>(null);

  const title = $derived.by(() => {
    if (share) return rows.length > 1 ? `Share ${rows.length} torrents` : "Share this torrent";
    return rows.length > 1 ? `Speed of ${rows.length} downloads` : "Speed of this download";
  });

  async function submit() {
    error = null;
    const change = share ? { seedRatio: ratio } : { maxBps: bpsOf(limitMb) ?? 0 };
    try {
      for (const { id } of rows) await api.changeDownload(id, change);
      onClose();
    } catch (err) {
      error = messageOf(err, "It could not be changed.");
    }
    onSaved();
  }
</script>

<Dialog
  {title}
  subtitle={rows.length > 1 ? undefined : rows[0]?.filename}
  width={420}
  {onClose}
  onSubmit={() => void submit()}
>
  {#if share}
    <ShareChoice bind:ratio />
  {:else}
    <label class="field">
      <span>{rows.length > 1 ? "Speed limit for each in MB/s" : "Speed limit in MB/s"}</span>
      <input type="number" min="0" step="any" data-autofocus bind:value={limitMb} placeholder="No limit" />
    </label>
    <p class="hint">The limits of the queue and of the settings count as well. The lowest one wins.</p>
  {/if}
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
