<script lang="ts">
  import { api } from "../ipc";
  import type { SigningKey } from "../types";

  let keys = $state<SigningKey[]>([]);
  let name = $state("");
  let publicKey = $state("");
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
      keys = await api.listSigningKeys();
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? failed;
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    void act("Could not load the approved keys.");
  });

  async function onAdd(e: SubmitEvent) {
    e.preventDefault();
    await act("Could not approve the key.", async () => {
      const saved = await api.addSigningKey({
        name: name.trim(),
        publicKey: publicKey.trim(),
      });
      name = publicKey = "";
      return `Approved ${saved.name} (${saved.id}).`;
    });
  }

  const onRemove = (key: SigningKey) =>
    act("Could not remove the key.", async () => {
      await api.deleteSigningKey(key.id);
      return `Removed ${key.name}.`;
    });
</script>

<div class="panel">
  <p class="hint">
    Some publishers sign their files with minisign. When a download has a .minisig file beside it, it
    is checked with the keys you approve here. A signature by any other key is shown as “present, not
    verified”. No key is ever approved for you.
  </p>

  {#if errorMsg}<p class="banner danger" role="alert">{errorMsg}</p>{/if}
  {#if notice}<p class="banner ok" role="status">{notice}</p>{/if}

  <ul>
    {#each keys as key (key.id)}
      <li>
        <div>
          <strong>{key.name}</strong>
          <span class="mono">{key.id}</span>
          <span class="mono hint">{key.publicKey}</span>
        </div>
        <button
          type="button"
          class="btn"
          disabled={busy}
          aria-label={`Remove ${key.name}`}
          onclick={() => void onRemove(key)}
        >
          Remove
        </button>
      </li>
    {:else}
      <li class="hint">No approved keys.</li>
    {/each}
  </ul>

  <form onsubmit={onAdd}>
    <label>
      <span>Name</span>
      <input type="text" bind:value={name} maxlength="64" required placeholder="Publisher" />
    </label>
    <label>
      <span>minisign public key</span>
      <textarea class="mono" rows="3" bind:value={publicKey} required placeholder="RW…"></textarea>
    </label>
    <p class="hint">Compare the key with a source you trust, such as the publisher’s own site.</p>
    <button type="submit" class="btn" disabled={busy}>Approve key</button>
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
  input,
  textarea {
    padding: var(--sp-1) var(--sp-2);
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
