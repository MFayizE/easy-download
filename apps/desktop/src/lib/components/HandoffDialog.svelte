<script lang="ts">
  import { api } from "../ipc";
  import type { DownloadRow, HandoffResult, SavedRemote } from "../types";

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

<svelte:window
  onkeydown={(e) => {
    if (row && e.key === "Escape") onClose();
  }}
/>

{#if row}
  <div class="scrim" role="presentation">
    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="handoff-title">
      <h2 id="handoff-title">Hand off download</h2>
      <p>{row.filename}</p>

      {#if remotes?.length === 0}
        <p>There are no saved remotes yet.</p>
      {/if}
      <form onsubmit={submit}>
        {#if target}
          <label class="field">
            <span>Remote</span>
            <!-- Consent is for one destination, so another one asks again. -->
            <select bind:value={remoteId} onchange={() => (sendHeaders = false)}>
              {#each remotes ?? [] as remote (remote.id)}
                <option value={remote.id}>{remote.label}</option>
              {/each}
            </select>
          </label>
          <p>
            Sends the link, the file name and the checksum to
            <span class="mono">{target.url}</span>. The download here is paused when the remote
            accepts it.
          </p>
          {#if headerNames.length > 0}
            <label class="consent">
              <input type="checkbox" bind:checked={sendHeaders} />
              <span>
                Also send these request headers to {target.label} this time:
                <strong>{headerNames.join(", ")}</strong>. They can hold your sign-in for the site.
              </span>
            </label>
          {/if}
        {/if}

        {#if errorMsg}<p class="err" role="alert">{errorMsg}</p>{/if}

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
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 60;
  }
  .dialog {
    width: min(460px, 92vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  h2 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  p {
    margin: 0 0 var(--sp-3);
    color: var(--text-secondary);
  }
  .field,
  .consent {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: var(--sp-3);
  }
  .consent {
    flex-direction: row;
    gap: var(--sp-2);
  }
  select,
  .btn {
    height: 28px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-subtle);
    color: var(--text-primary);
    font-size: var(--fs-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
  .btn {
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    border-color: transparent;
    color: var(--on-accent);
  }
  .err {
    color: var(--status-danger);
  }
  .mono {
    font-family: var(--font-mono);
  }
</style>
