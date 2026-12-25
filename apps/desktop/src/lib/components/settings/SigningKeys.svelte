<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { SigningKey } from "../../types";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let keys = $state.raw<SigningKey[]>([]);
  let name = $state("");
  let publicKey = $state("");
  const task = new Task();

  const read = async () => {
    keys = await api.listSigningKeys();
  };
  void task.run("Could not load the approved keys.", read);

  const add = () =>
    task.run("Could not approve the key.", async () => {
      const saved = await api.addSigningKey({ name: name.trim(), publicKey: publicKey.trim() });
      name = publicKey = "";
      await read();
      return `Approved ${saved.name} (${saved.id}).`;
    });

  const remove = (key: SigningKey) =>
    task.run("Could not remove the key.", async () => {
      await api.deleteSigningKey(key.id);
      await read();
      return `Removed ${key.name}.`;
    });
</script>

<p class="hint">
  Some publishers sign their files with minisign. When a download has a .minisig file beside it, it is
  checked with the keys that you approve here. A signature by any other key is shown as “present, not
  verified”. No key is ever approved for you.
</p>
<SavedList items={keys} nameOf={(key) => key.name} disabled={task.busy} onRemove={remove}>
  {#snippet children(key)}
    <span class="mono hint">{key.id}</span>
    <span class="mono hint">{key.publicKey}</span>
  {/snippet}
</SavedList>
<form
  class="stack"
  onsubmit={(e) => {
    e.preventDefault();
    void add();
  }}
>
  <div class="grid2">
    <label class="field">
      <span>Name of the publisher</span>
      <input type="text" bind:value={name} maxlength="64" required placeholder="Publisher" />
    </label>
    <label class="field">
      <span>Its minisign public key</span>
      <input type="text" class="mono" bind:value={publicKey} required placeholder="RW…" />
    </label>
  </div>
  <TaskMessage {task} />
  <div class="actions">
    <span class="hint">Compare the key with a source that you trust.</span>
    <button type="submit" class="btn" disabled={task.busy}>Approve key</button>
  </div>
</form>
