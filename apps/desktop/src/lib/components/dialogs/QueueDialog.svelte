<script lang="ts">
  import { untrack } from "svelte";
  import { messageOf } from "../../errors";
  import { api } from "../../ipc";
  import { MAIN_QUEUE, queueRules } from "../../queues";
  import type { DownloadRow, QueueDto } from "../../types";
  import ChoiceCards from "../ChoiceCards.svelte";
  import Dialog from "../Dialog.svelte";

  let {
    rows,
    queues,
    onMoved,
    onClose,
  }: {
    rows: DownloadRow[];
    queues: readonly QueueDto[];
    onMoved: () => void;
    onClose: () => void;
  } = $props();

  const all = $derived([
    { value: MAIN_QUEUE, label: "Main queue", hint: "Follows the general settings only" },
    ...queues.map((queue) => ({ value: queue.id, label: queue.name, hint: queueRules(queue) })),
  ]);
  let chosen = $state(
    untrack(() => {
      const now = rows[0]?.queue ?? MAIN_QUEUE;
      return all.find((queue) => queue.value !== now)?.value ?? MAIN_QUEUE;
    }),
  );
  let busy = $state(false);
  let error = $state<string | null>(null);

  const waiting = $derived(rows.some((row) => row.state === "Paused" || row.state === "Failed"));

  async function submit() {
    if (busy) return;
    busy = true;
    error = null;
    let done = 0;
    for (const row of rows) {
      try {
        await api.resumeDownload(row.id, false, chosen);
        done += 1;
      } catch (err) {
        error ??= messageOf(err, "The download could not be moved.");
      }
    }
    busy = false;
    if (done > 0) onMoved();
    if (error === null) onClose();
  }
</script>

<Dialog
  title={rows.length > 1 ? `Move ${rows.length} downloads to a queue` : "Move to a queue"}
  subtitle={rows.length > 1 ? undefined : rows[0]?.filename}
  width={420}
  {onClose}
  onSubmit={() => void submit()}
>
  <ChoiceCards label="Queue" options={all} bind:value={chosen} />
  {#if waiting}<p class="hint">Paused and failed downloads go on in that queue.</p>{/if}
  {#if error}<p class="message err" role="alert">{error}</p>{/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Cancel</button>
    <button type="submit" class="btn primary" data-autofocus disabled={busy}>Move</button>
  {/snippet}
</Dialog>

<style>
  p {
    margin: 0;
  }
</style>
