<script lang="ts">
  import { messageOf } from "../errors";
  import { api } from "../ipc";
  import type { DownloadRow, HandoffResult, SavedRemote } from "../types";
  import Dialog from "./Dialog.svelte";

  let {
    rows,
    onClose,
    onDone,
    onManageRemotes,
  }: {
    rows: readonly DownloadRow[];
    onClose: () => void;
    /** Called with the downloads that a remote accepted. */
    onDone: (results: HandoffResult[]) => void;
    onManageRemotes: () => void;
  } = $props();

  let remotes = $state<SavedRemote[] | null>(null);
  let remoteId = $state("");
  let headerNames = $state<string[]>([]);
  let sendHeaders = $state(false);
  let busy = $state(true);
  let errorMsg = $state<string | null>(null);
  /** Not accepted yet. A second try must not send the others again. */
  // svelte-ignore state_referenced_locally
  let left = $state.raw(rows);

  const target = $derived(remotes?.find((r) => r.id === remoteId));
  const many = $derived(left.length > 1);

  async function load() {
    try {
      const [found, ...details] = await Promise.all([
        api.listRemotes(),
        ...rows.map((row) => api.getDownloadDetail(row.id)),
      ]);
      headerNames = [...new Set(details.flatMap((d) => d.requestHeaderNames ?? []))];
      remotes = found;
      remoteId = found[0]?.id ?? "";
    } catch (err) {
      errorMsg = messageOf(err, "Could not load the saved remotes.");
    } finally {
      busy = false;
    }
  }
  void load();

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!target) return;
    busy = true;
    errorMsg = null;
    const done: HandoffResult[] = [];
    const failed: DownloadRow[] = [];
    let reason = "";
    for (const row of left) {
      try {
        done.push(await api.handoffDownload({ id: row.id, remoteId: target.id, sendHeaders }));
      } catch (err) {
        failed.push(row);
        reason = messageOf(err, "The hand-off failed.");
      }
    }
    busy = false;
    if (done.length > 0) onDone(done);
    if (failed.length === 0) {
      onClose();
      return;
    }
    errorMsg = left.length > 1 ? `${failed.length} not handed off. ${reason}` : reason;
    left = failed;
  }
</script>

<Dialog
  title={many ? `Send ${left.length} downloads to another computer` : "Send to another computer"}
  subtitle={left.map((r) => r.filename).join(", ")}
  width={460}
  {onClose}
>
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
            {busy ? "Sending…" : "Send"}
          </button>
        {/if}
      </div>
    </form>
</Dialog>
