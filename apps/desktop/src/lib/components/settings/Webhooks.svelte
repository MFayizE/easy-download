<script lang="ts">
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { PostProcSettingsDto } from "../../types";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  type Change = (now: PostProcSettingsDto) => Partial<PostProcSettingsDto>;

  let {
    webhooks,
    update,
    onChanged,
  }: {
    webhooks: PostProcSettingsDto["webhooks"];
    update: (change: Change) => Promise<PostProcSettingsDto>;
    onChanged: (next: PostProcSettingsDto) => void;
  } = $props();

  const FORMATS: Record<string, string> = {
    generic_json: "JSON",
    discord: "Discord",
    telegram: "Telegram",
    ntfy: "ntfy",
  };

  let name = $state("");
  let template = $state("generic_json");
  let secretUrl = $state("");
  const task = new Task();

  function add() {
    const label = name.trim();
    const secret = secretUrl.trim();
    // The field is emptied before the request, so the address is not kept after a failure either.
    secretUrl = "";
    void task.run("Could not save the webhook.", async () => {
      await api.vaultSetSecret({ kind: "webhook", label, secret });
      onChanged(
        await update((now) => ({
          webhooks: [
            ...now.webhooks.filter((w) => w.name !== label),
            { name: label, enabled: true, template },
          ],
        })),
      );
      name = "";
      return `Saved ${label}.`;
    });
  }

  const remove = (label: string) =>
    task.run("Could not remove the webhook.", async () => {
      onChanged(await update((now) => ({ webhooks: now.webhooks.filter((w) => w.name !== label) })));
      await api.vaultDeleteSecret({ kind: "webhook", label });
      return `Removed ${label}.`;
    });
</script>

<section class="panel" id={anchor("webhooks")}>
  <h3>Webhooks</h3>
  <p class="hint">
    Called after each download. The addresses are secrets: they are kept in the credential store and
    never shown again. Addresses in your own network are refused.
  </p>
  <SavedList
    items={webhooks.map((hook) => ({ ...hook, id: hook.name }))}
    nameOf={(hook) => hook.name}
    disabled={task.busy}
    onRemove={(hook) => remove(hook.name)}
  >
    {#snippet children(hook)}
      <span class="hint">{FORMATS[hook.template] ?? hook.template}</span>
    {/snippet}
  </SavedList>
  <form
    class="inline"
    onsubmit={(e) => {
      e.preventDefault();
      add();
    }}
  >
    <input type="text" aria-label="Name of the webhook" required bind:value={name} placeholder="Name" />
    <select aria-label="Format" bind:value={template}>
      {#each Object.entries(FORMATS) as [value, label] (value)}<option {value}>{label}</option>{/each}
    </select>
    <input
      type="password"
      aria-label="Address of the webhook"
      required
      autocomplete="off"
      bind:value={secretUrl}
      placeholder="https://…"
    />
    <button type="submit" class="btn" disabled={task.busy}>Add</button>
  </form>
  <TaskMessage {task} />
</section>
