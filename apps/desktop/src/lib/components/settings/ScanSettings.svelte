<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { PostProcSettingsDto, PostProcSettingsView } from "../../types";
  import SwitchRow from "./SwitchRow.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let view = $state.raw<PostProcSettingsView | null>(null);
  let keyDraft = $state("");
  const task = new Task();

  void task.run("The settings could not be read.", async () => {
    view = await api.getPostprocSettings();
  });

  const change = (edit: (now: PostProcSettingsDto) => Partial<PostProcSettingsDto>) =>
    task.run("Could not save the settings.", async () => {
      // The daemon takes all of these settings at once; other sections may have changed theirs.
      const { settings } = await api.getPostprocSettings();
      view = await api.updatePostprocSettings({ ...settings, ...edit(settings) });
    });

  const readVault = async () => {
    const { vault_configured } = await api.getPostprocSettings();
    if (view) view = { ...view, vault_configured };
  };

  function saveKey() {
    const secret = keyDraft.trim();
    keyDraft = "";
    void task.run("Could not save the key.", async () => {
      await api.vaultSetSecret({ kind: "virustotal_api_key", secret });
      await readVault();
      return view?.vault_configured.memory_only
        ? "The key is kept until Downdeck closes (portable mode)."
        : "The key is saved in the credential store of the system.";
    });
  }

  const clearKey = () =>
    task.run("Could not remove the key.", async () => {
      await api.vaultDeleteSecret({ kind: "virustotal_api_key" });
      await readVault();
      return "The key was removed.";
    });
</script>

{#if view}
  {@const saved = view.vault_configured.virustotal_api_key}
  <SwitchRow
    label="Scan finished downloads"
    hint="With the virus scanner of this computer."
    checked={view.settings.av.enabled}
    disabled={task.busy}
    onChange={(enabled) => change((now) => ({ av: { ...now.av, enabled } }))}
  />
  <SwitchRow
    label="Look finished downloads up on VirusTotal"
    hint="Sends only the SHA-256 of a file, never the file."
    checked={view.settings.virustotal_enabled}
    disabled={task.busy}
    onChange={(virustotal_enabled) => change(() => ({ virustotal_enabled }))}
  />
  {#if view.settings.virustotal_enabled || saved}
    <div class="inline">
      {#if saved}<span class="badge ok">Key saved</span>{/if}
      <input
        type="password"
        autocomplete="off"
        aria-label="VirusTotal API key"
        placeholder={saved ? "Replace the VirusTotal API key…" : "Your VirusTotal API key"}
        bind:value={keyDraft}
      />
      <button
        type="button"
        class="btn"
        aria-label="Save: VirusTotal API key"
        disabled={task.busy || !keyDraft.trim()}
        onclick={saveKey}
      >
        Save
      </button>
      {#if saved}
        <button
          type="button"
          class="btn"
          aria-label="Clear: VirusTotal API key"
          disabled={task.busy}
          onclick={() => void clearKey()}
        >
          Clear
        </button>
      {/if}
    </div>
  {/if}
{/if}
<TaskMessage {task} />
