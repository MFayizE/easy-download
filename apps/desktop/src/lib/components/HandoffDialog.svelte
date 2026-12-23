<script lang="ts">
  import { api } from "../ipc";
  import type { DownloadRow, HandoffResult, SavedRemote } from "../types";
  import Dialog from "./Dialog.svelte";

  let {
    row,
    headerNames = [],
    onClose,
    onDone,
    onManageRemotes,
  }: {
    /** The download to hand off; the dialog is open while this is set. */
    row: DownloadRow | null;
    headerNames?: readonly string[];
    onClose: () => void;
    onDone: (result: HandoffResult) => void;
    onManageRemotes: () => void;
  } = $props();

  let remotes = $state<SavedRemote[] | null>(null);
  let remoteId = $state("");
  let sendHeaders = $state(false);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  const target = $derived(remotes?.find((r) => r.id === remoteId));
  const id = $derived(row?.id);

  // Every opening starts without consent.
  $effect(() => {
    if (!id) return;
    remotes = null;
    remoteId = "";
    sendHeaders = false;
    busy = false;
    errorMsg = null;
    api
      .listRemotes()
      .then((found) => {
        remotes = found;
        remoteId = found[0]?.id ?? "";
      })
      .catch(() => (errorMsg = "Could not load the saved remotes."));
  });

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!row || !target) return;
    busy = true;
    errorMsg = null;
    try {
      onDone(await api.handoffDownload({ id: row.id, remoteId: target.id, sendHeaders }));
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? "The hand-off failed.";
    } finally {
      busy = false;
    }
  }
</script>

{#if row}
  <Dialog title="Hand off download" subtitle={row.filename} width={460} {onClose}>
    {#if remotes?.length === 0}
      <p class="hint">There are no saved remotes yet.</p>
    {/if}
    <form class="stack" onsubmit={submit}>
      {#if target}
        <label class="field">
          <span>Remote</span>
          <!-- Consent is for one destination, so another one asks again. -->
          <select data-autofocus bind:value={remoteId} onchange={() => (sendHeaders = false)}>
            {#each remotes ?? [] as remote (remote.id)}
              <option value={remote.id}>{remote.label}</option>
            {/each}
          </select>
        </label>
        <p class="hint">
          Sends the link, the file name and the checksum to
          <span class="mono">{target.url}</span>. The download here is paused when the remote
          accepts it.
        </p>
        {#if headerNames.length > 0}
          <label class="check">
            <input type="checkbox" bind:checked={sendHeaders} />
            <span>
              Also send these request headers to {target.label} this time:
              <strong>{headerNames.join(", ")}</strong>. They can hold your sign-in for the site.
            </span>
          </label>
        {/if}
      {/if}

      {#if errorMsg}<p class="message err" role="alert">{errorMsg}</p>{/if}

      <div class="actions">
        <button type="button" class="btn" onclick={onClose}>Cancel</button>
        {#if remotes?.length === 0}
          <button type="button" class="btn primary" onclick={onManageRemotes}>Add a remote…</button>
        {:else}
          <button type="submit" class="btn primary" disabled={busy || !target}>
            {busy ? "Handing off…" : "Hand off"}
          </button>
        {/if}
      </div>
    </form>
  </Dialog>
{/if}
