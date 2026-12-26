<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { VaultConfiguredView } from "../../types";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  const SECRETS = [
    { kind: "s3_access_key", label: "S3 / R2 access key ID" },
    { kind: "s3_secret_key", label: "S3 / R2 secret access key" },
    { kind: "hf_token", label: "Hugging Face token" },
    { kind: "github_token", label: "GitHub token" },
    { kind: "ssh_private_key", label: "SSH private key (OpenSSH PEM)" },
    { kind: "ssh_passphrase", label: "SSH key passphrase" },
    { kind: "sftp_password", label: "SFTP password" },
    { kind: "ftp_password", label: "FTPS / FTP password" },
  ] as const satisfies readonly { kind: keyof VaultConfiguredView; label: string }[];

  let vault = $state.raw<VaultConfiguredView | null>(null);
  // Never filled from the daemon: it only says which secrets exist.
  let drafts = $state<Partial<Record<string, string>>>({});
  const task = new Task();

  const readVault = async () => {
    vault = (await api.getPostprocSettings()).vault_configured;
  };
  void task.run("The vault could not be read.", readVault);

  function save(kind: string, label: string) {
    const secret = (drafts[kind] ?? "").trim();
    if (!secret) return;
    // The field is emptied before the request, so the secret is not kept after a failure either.
    drafts[kind] = "";
    void task.run(`Could not save: ${label}.`, async () => {
      await api.vaultSetSecret({ kind, secret });
      await readVault();
      return `Saved: ${label}.`;
    });
  }

  /** `site`: the login of this site only. */
  const clear = (kind: string, name: string, site?: string) =>
    task.run(`Could not remove: ${name}.`, async () => {
      await api.vaultDeleteSecret({ kind, ...(site && { label: site }) });
      await readVault();
      return `Removed: ${name}.`;
    });
</script>

<p class="hint">
  {vault?.memory_only
    ? "Portable mode: secrets stay in memory and are gone when Downdeck closes."
    : "Kept in the credential store of the system. Saved secrets are never shown again."}
</p>
<TaskMessage {task} />
<div class="secrets">
  {#each SECRETS as { kind, label } (kind)}
    {@const saved = vault?.[kind] === true}
    <form
      class="secret"
      onsubmit={(e) => {
        e.preventDefault();
        save(kind, label);
      }}
    >
      <label for={`secret-${kind}`}>{label}</label>
      {#if saved}<span class="badge ok">Saved</span>{:else}<span></span>{/if}
      <input
        id={`secret-${kind}`}
        class="input"
        type="password"
        autocomplete="off"
        placeholder={saved ? "Replace…" : "Not set"}
        bind:value={drafts[kind]}
      />
      {#if saved && !drafts[kind]?.trim()}
        <button
          type="button"
          class="btn"
          aria-label={`Clear: ${label}`}
          disabled={task.busy}
          onclick={() => void clear(kind, label)}
        >
          Clear
        </button>
      {:else}
        <button
          type="submit"
          class="btn"
          aria-label={`Save: ${label}`}
          disabled={task.busy || !drafts[kind]?.trim()}
        >
          Save
        </button>
      {/if}
    </form>
  {/each}
</div>

{#if vault?.site_logins.length}
  <h4>Logins of sites</h4>
  <SavedList
    items={vault.site_logins.map((id) => ({ id }))}
    nameOf={({ id }) => id}
    disabled={task.busy}
    onRemove={({ id }) => clear("site_login", id, id)}
  />
{/if}

<style>
  h4 {
    margin: var(--sp-4) 0 var(--sp-2);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  .secrets {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .secret {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 52px minmax(0, 1fr) 58px;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
  }
</style>
