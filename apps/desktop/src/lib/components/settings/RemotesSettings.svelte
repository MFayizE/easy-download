<script lang="ts">
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { SavedRemote } from "../../types";
  import QrCode from "./QrCode.svelte";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let remotes = $state.raw<SavedRemote[]>([]);
  let label = $state("");
  let url = $state("");
  let pin = $state("");
  let apiKey = $state("");
  /** The computer whose address is shown for a phone. */
  let onPhone = $state<string | null>(null);
  const task = new Task();

  const read = async () => {
    remotes = await api.listRemotes();
  };
  void task.run("Could not load the saved computers.", read);

  function add() {
    const key = apiKey.trim();
    // The field is emptied before the request, so the key is not kept after a failure either.
    apiKey = "";
    void task.run("Could not save the computer.", async () => {
      const saved = await api.addRemote({
        label: label.trim(),
        url: url.trim(),
        apiKey: key,
        ...(pin.trim() ? { pinSha256: pin.trim() } : {}),
      });
      label = url = pin = "";
      await read();
      return `Saved ${saved.label}.`;
    });
  }

  const remove = (remote: SavedRemote) =>
    task.run("Could not remove the computer.", async () => {
      await api.deleteRemote(remote.id);
      await read();
      return `Removed ${remote.label} and its key.`;
    });
</script>

<section class="panel" id={anchor("remote-list")}>
  <h3>Saved computers</h3>
  <p class="hint">
    Other computers that run Downdeck with remote access, such as a home server. A download can be
    sent to them from its menu. Their keys are kept in the credential store of this computer.
  </p>
  <SavedList
    items={remotes}
    nameOf={(remote) => remote.label}
    disabled={task.busy}
    onRemove={remove}
  >
    {#snippet children(remote)}
      <span class="hint">{remote.url}</span>
      <span class="hint">
        {remote.pinSha256
          ? `Own certificate, ${remote.pinSha256.slice(0, 16)}…`
          : "Certificate checked by the system"}
      </span>
      {#if onPhone === remote.id}
        <div class="phone">
          <QrCode text={remote.url} label={`QR code with the address of ${remote.label}`} />
          <p class="hint">
            Scan this with your phone to open {remote.label} there. The page asks for the API key, which
            is not in the code.
          </p>
        </div>
      {/if}
    {/snippet}
    {#snippet extra(remote)}
      <button
        type="button"
        class="btn small"
        aria-expanded={onPhone === remote.id}
        aria-label={`Open ${remote.label} on a phone`}
        onclick={() => (onPhone = onPhone === remote.id ? null : remote.id)}
      >
        On a phone
      </button>
    {/snippet}
  </SavedList>
  <TaskMessage {task} />
</section>

<section class="panel">
  <h3>Add a computer</h3>
  <form
    class="stack"
    onsubmit={(e) => {
      e.preventDefault();
      add();
    }}
  >
    <div class="grid2">
      <label class="field">
        <span>Name</span>
        <input type="text" bind:value={label} maxlength="64" required placeholder="nas" />
      </label>
      <label class="field">
        <span>Address</span>
        <input type="url" bind:value={url} required placeholder="https://nas.example:8443" />
      </label>
      <label class="field">
        <span>API key</span>
        <input type="password" bind:value={apiKey} required autocomplete="off" />
      </label>
      <label class="field">
        <span>Certificate SHA-256 <span class="optional">(only if self-signed)</span></span>
        <input type="text" class="mono" bind:value={pin} />
      </label>
    </div>
    <div class="actions">
      <button type="submit" class="btn primary" disabled={task.busy}>Save computer</button>
    </div>
  </form>
</section>

<style>
  .phone {
    display: flex;
    align-items: center;
    gap: var(--sp-4);
    padding: var(--sp-3) 0;
  }
</style>
