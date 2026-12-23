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

<div class="stack">
  <p class="hint">
    Other computers that run Downdeck with remote access. Downloads can be handed off to them
    from the inspector. Keys are kept in the credential store of this computer.
  </p>

  {#if errorMsg}<p class="message err" role="alert">{errorMsg}</p>{/if}
  {#if notice}<p class="message ok" role="status">{notice}</p>{/if}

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

  <form class="panel" onsubmit={onAdd}>
    <label class="field">
      <span>Name</span>
      <input type="text" bind:value={label} maxlength="64" required placeholder="nas" />
    </label>
    <label class="field">
      <span>Address (HTTPS only)</span>
      <input type="url" bind:value={url} required placeholder="https://nas.example:8443" />
    </label>
    <label class="field">
      <span>API key</span>
      <input type="password" bind:value={apiKey} required autocomplete="off" />
    </label>
    <label class="field">
      <span>Certificate SHA-256 (for a self-signed certificate)</span>
      <input type="text" class="mono" bind:value={pin} placeholder="Optional" />
    </label>
    <button type="submit" class="btn primary" disabled={busy}>Save remote</button>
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
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
</style>
