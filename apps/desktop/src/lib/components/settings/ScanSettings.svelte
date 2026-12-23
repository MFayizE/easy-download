<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { PostProcSettingsView } from "../../types";
  import TaskMessage from "./TaskMessage.svelte";

  let view = $state.raw<PostProcSettingsView | null>(null);
  let localScan = $state(false);
  let virusTotal = $state(false);
  let keyDraft = $state("");
  const task = new Task();

  function show(next: PostProcSettingsView) {
    view = next;
    localScan = next.settings.av.enabled;
    virusTotal = next.settings.virustotal_enabled;
  }
  void task.run("The settings could not be read.", async () => {
    show(await api.getPostprocSettings());
  });

  function onsubmit(e: SubmitEvent) {
    e.preventDefault();
    void task.run("Could not save the settings.", async () => {
      // The daemon takes all of these settings at once; other sections may have changed theirs.
      const { settings } = await api.getPostprocSettings();
      show(
        await api.updatePostprocSettings({
          ...settings,
          av: { ...settings.av, enabled: localScan },
          virustotal_enabled: virusTotal,
        }),
      );
      return "Settings saved.";
    });
  }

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

<TaskMessage {task} />
{#if view}
  {@const saved = view.vault_configured.virustotal_api_key}
  <form class="stack" {onsubmit}>
    <label class="check">
      <input type="checkbox" bind:checked={localScan} />
      <span>Scan finished downloads with the virus scanner of this computer</span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={virusTotal} />
      <span>Look up the SHA-256 of finished downloads on VirusTotal. The file is never uploaded.</span>
    </label>
    <div class="actions">
      <button type="submit" class="btn primary" disabled={task.busy}>Save settings</button>
    </div>
  </form>
  <div class="inline">
    <span class="badge" class:ok={saved}>{saved ? "Key saved" : "No key"}</span>
    <input
      type="password"
      autocomplete="off"
      aria-label="VirusTotal API key"
      placeholder={saved ? "Replace the VirusTotal API key…" : "VirusTotal API key"}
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
