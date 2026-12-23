<script lang="ts">
  import { api } from "../ipc";
  import type { SavedRemote } from "../types";

  let remotes = $state<SavedRemote[]>([]);
  let label = $state("");
  let url = $state("");
  let pin = $state("");
  let apiKey = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let notice = $state<string | null>(null);

  /** Runs one action, then reads the list again. */
  async function act(failed: string, action?: () => Promise<string>) {
    busy = true;
    errorMsg = null;
    notice = null;
    try {
      if (action) notice = await action();
      remotes = await api.listRemotes();
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? failed;
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    void act("Could not load the saved remotes.");
  });

  async function onAdd(e: SubmitEvent) {
    e.preventDefault();
    const key = apiKey.trim();
    // The field is emptied before the request, so the key is not kept after a failure either.
    apiKey = "";
    await act("Could not save the remote.", async () => {
      const saved = await api.addRemote({
        label: label.trim(),
        url: url.trim(),
        apiKey: key,
        ...(pin.trim() ? { pinSha256: pin.trim() } : {}),
      });
      label = url = pin = "";
      return `Saved ${saved.label}.`;
    });
  }

  const onRemove = (remote: SavedRemote) =>
    act("Could not remove the remote.", async () => {
      await api.deleteRemote(remote.id);
      return `Removed ${remote.label} and its key.`;
    });
</script>

<div class="panel">
  <p class="hint">
    Other computers that run EASY DOWNLOAD with remote access. Downloads can be handed off to them
    from the inspector. Keys are kept in the credential store of this computer.
  </p>

  {#if errorMsg}<p class="banner danger" role="alert">{errorMsg}</p>{/if}
  {#if notice}<p class="banner ok" role="status">{notice}</p>{/if}

  <ul>
    {#each remotes as remote (remote.id)}
      <li>
        <div>
          <strong>{remote.label}</strong>
          <span class="mono">{remote.url}</span>
          <span class="hint">
            {remote.pinSha256
              ? `Certificate pinned: ${remote.pinSha256.slice(0, 16)}…`
              : "Certificate checked by the system"}
          </span>
        </div>
        <button
          type="button"
          class="btn"
          disabled={busy}
          aria-label={`Remove ${remote.label}`}
          onclick={() => void onRemove(remote)}
        >
          Remove
        </button>
      </li>
    {:else}
      <li class="hint">No saved remotes.</li>
    {/each}
  </ul>

  <form onsubmit={onAdd}>
    <label>
      <span>Name</span>
      <input type="text" bind:value={label} maxlength="64" required placeholder="nas" />
    </label>
    <label>
      <span>Address (HTTPS only)</span>
      <input type="url" bind:value={url} required placeholder="https://nas.example:8443" />
    </label>
    <label>
      <span>API key</span>
      <input type="password" bind:value={apiKey} required autocomplete="off" />
    </label>
    <label>
      <span>Certificate SHA-256 (for a self-signed certificate)</span>
      <input type="text" class="mono" bind:value={pin} placeholder="Optional" />
    </label>
    <button type="submit" class="btn" disabled={busy}>Save remote</button>
  </form>
</div>

<style>
  .panel,
  form,
  label,
  li > div {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  li > div,
  label {
    gap: 2px;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  label,
  .hint {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    padding: var(--sp-2) 0;
    border-bottom: var(--hairline) solid var(--border-subtle);
  }
  input {
    height: 30px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
  }
  .btn {
    align-self: flex-start;
    padding: 4px 10px;
    font-size: var(--fs-xs);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-strong);
    background: var(--bg-surface);
    color: var(--text-primary);
    cursor: pointer;
  }
  .banner {
    margin: 0;
    font-size: var(--fs-xs);
  }
  .danger {
    color: var(--status-danger);
  }
  .ok {
    color: var(--status-ok);
  }
  .mono {
    font-family: var(--font-mono);
  }
</style>
