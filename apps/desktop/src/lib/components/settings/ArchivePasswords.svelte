<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import PasswordInput from "../PasswordInput.svelte";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { names, onChanged }: { names: readonly string[]; onChanged: () => Promise<void> } = $props();

  let name = $state("");
  let secret = $state("");
  const task = new Task();

  function add() {
    const label = name.trim();
    const password = secret;
    if (!label || !password) return;
    // Not kept after a failure either.
    secret = "";
    void task.run("Could not save the password.", async () => {
      await api.vaultSetSecret({ kind: "archive_password", label, secret: password });
      await onChanged();
      name = "";
      return `Saved the password ${label}.`;
    });
  }

  const remove = (label: string) =>
    task.run("Could not remove the password.", async () => {
      await api.vaultDeleteSecret({ kind: "archive_password", label });
      await onChanged();
      return `Removed the password ${label}.`;
    });
</script>

<details class="advanced">
  <summary>
    Passwords for archives
    {#if names.length > 0}<span class="badge">{names.length}</span>{/if}
  </summary>
  <p class="hint">
    Tried one after the other when an archive has a password. They are kept in the credential store
    and never shown again.
  </p>
  <SavedList
    items={names.map((id) => ({ id }))}
    nameOf={({ id }) => id}
    disabled={task.busy}
    onRemove={({ id }) => remove(id)}
  />
  <form
    class="grid2"
    onsubmit={(e) => {
      e.preventDefault();
      add();
    }}
  >
    <input
      type="text"
      class="input"
      aria-label="Name of the password"
      required
      bind:value={name}
      placeholder="Name, for example the website"
    />
    <PasswordInput label="Password for archives" bind:value={secret} placeholder="Password" />
    <button type="submit" class="btn add" disabled={task.busy || !name.trim() || !secret}>
      Add password
    </button>
  </form>
  <TaskMessage {task} />
</details>

<style>
  .add {
    justify-self: start;
  }
</style>
