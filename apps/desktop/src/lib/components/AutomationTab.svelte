<script lang="ts">
  import { api } from "../ipc";
  import { anchor } from "../settingsIndex";
  import { Task } from "../task.svelte";
  import type { PostProcSettingsDto } from "../types";
  import TaskMessage from "./settings/TaskMessage.svelte";

  let settings = $state<PostProcSettingsDto | null>(null);
  let hookArgs = $state("");
  let name = $state("");
  let template = $state("generic_json");
  let secretUrl = $state("");
  const form = new Task();
  const hooks = new Task();

  function show(next: PostProcSettingsDto) {
    settings = next;
    hookArgs = next.hook.args_template.join("\n");
  }
  void form.run("Could not load the automation settings.", async () => {
    show((await api.getPostprocSettings()).settings);
  });

  /** The daemon takes all of these settings at once; other sections may have changed theirs. */
  async function update(change: (now: PostProcSettingsDto) => Partial<PostProcSettingsDto>) {
    const { settings: now } = await api.getPostprocSettings();
    return (await api.updatePostprocSettings({ ...now, ...change(now) })).settings;
  }

  function save() {
    const edited = $state.snapshot(settings);
    if (!edited) return;
    void form.run("Could not save the automation settings.", async () => {
      show(
        await update(() => ({
          sibling_checksum_autofetch: edited.sibling_checksum_autofetch,
          auto_extract: edited.auto_extract,
          delete_archive_after_extract: edited.delete_archive_after_extract,
          hook: {
            ...edited.hook,
            args_template: hookArgs
              .split(/\r?\n/)
              .map((arg) => arg.trim())
              .filter(Boolean),
          },
        })),
      );
      return "Automation settings saved.";
    });
  }

  function addWebhook(e: SubmitEvent) {
    e.preventDefault();
    const label = name.trim();
    const secret = secretUrl.trim();
    // The field is emptied before the request, so the address is not kept after a failure either.
    secretUrl = "";
    void hooks.run("Could not save the webhook.", async () => {
      await api.vaultSetSecret({ kind: "webhook", label, secret });
      const { webhooks } = await update((now) => ({
        webhooks: [
          ...now.webhooks.filter((w) => w.name !== label),
          { name: label, enabled: true, template },
        ],
      }));
      if (settings) settings.webhooks = webhooks;
      name = "";
      return `Saved ${label}.`;
    });
  }

  const removeWebhook = (label: string) =>
    hooks.run("Could not remove the webhook.", async () => {
      const { webhooks } = await update((now) => ({
        webhooks: now.webhooks.filter((w) => w.name !== label),
      }));
      if (settings) settings.webhooks = webhooks;
      await api.vaultDeleteSecret({ kind: "webhook", label });
      return `Removed ${label}.`;
    });
</script>

<form
  class="panel"
  id={anchor("extract")}
  onsubmit={(e) => {
    e.preventDefault();
    save();
  }}
>
  <h3>After a download</h3>
  {#if settings}
    <label class="check">
      <input type="checkbox" bind:checked={settings.sibling_checksum_autofetch} />
      <span>
        Look for a checksum file (<code>.sha256</code>, <code>.sha512</code>) beside the download on
        the same site
      </span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={settings.auto_extract} />
      <span>Extract archives</span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={settings.delete_archive_after_extract} />
      <span>Delete the archive after extraction, but never when a checksum did not match</span>
    </label>
    <details class="advanced" id={anchor("hook")}>
      <summary>Advanced: run a program</summary>
      <div class="stack">
        <label class="check">
          <input type="checkbox" bind:checked={settings.hook.enabled} />
          <span>Run this program after each download</span>
        </label>
        <div class="inline">
          <input
            type="text"
            readonly
            aria-label="Program"
            value={settings.hook.executable}
            placeholder="No program chosen"
          />
          <button
            type="button"
            class="btn"
            aria-label="Browse: Program"
            onclick={() =>
              void form.run("No program was chosen.", async () => {
                const { path } = await api.pickFile();
                if (path && settings) settings.hook.executable = path;
              })}
          >
            Browse…
          </button>
        </div>
        <label class="field">
          <span>
            Arguments, one in each line: {"{file}"}, {"{dir}"}, {"{filename}"}, {"{sha256}"},
            {"{blake3}"}
          </span>
          <textarea class="mono" rows="3" bind:value={hookArgs}></textarea>
        </label>
        <p class="hint">
          The program gets the arguments as they are (<code>argv</code> only). No shell reads them.
        </p>
      </div>
    </details>
  {/if}
  <TaskMessage task={form} />
  {#if settings}
    <div class="actions">
      <button type="submit" class="btn primary" disabled={form.busy}>
        Save automation settings
      </button>
    </div>
  {/if}
</form>

<form class="panel" id={anchor("webhooks")} onsubmit={addWebhook}>
  <h3>Webhooks</h3>
  <p class="hint">
    Called after each download. The addresses are secrets: they are kept in the credential store and
    never shown again. Addresses in your own network are refused.
  </p>
  {#each settings?.webhooks ?? [] as hook (hook.name)}
    <div class="inline">
      <strong>{hook.name}</strong>
      <span class="badge">{hook.template.replace("_", " ")}</span>
      <button
        type="button"
        class="btn small"
        aria-label={`Remove: ${hook.name}`}
        disabled={hooks.busy}
        onclick={() => void removeWebhook(hook.name)}
      >
        Remove
      </button>
    </div>
  {/each}
  <div class="inline">
    <input
      type="text"
      aria-label="Name of the webhook"
      required
      bind:value={name}
      placeholder="Name"
    />
    <select aria-label="Format" bind:value={template}>
      <option value="generic_json">JSON</option>
      <option value="discord">Discord</option>
      <option value="telegram">Telegram</option>
      <option value="ntfy">ntfy</option>
    </select>
    <input
      type="password"
      aria-label="Address of the webhook"
      required
      autocomplete="off"
      bind:value={secretUrl}
      placeholder="https://…"
    />
    <button type="submit" class="btn" disabled={hooks.busy || !settings}>Add</button>
  </div>
  <TaskMessage task={hooks} />
</form>
