<script lang="ts">
  import { api } from "./api";
  import Dialog from "./components/Dialog.svelte";
  import type { SettingsView } from "./types";

  let { onClose, onError }: { onClose: () => void; onError: (e: unknown) => string } = $props();

  let settings = $state<SettingsView | null>(null);
  let message = $state<{ text: string; ok: boolean } | null>(null);
  let busy = $state(false);

  $effect(() => {
    void api.settings().then(
      (s) => (settings = s),
      (e) => (message = { text: onError(e), ok: false }),
    );
  });

  async function save(e: SubmitEvent) {
    e.preventDefault();
    if (!settings || busy) return;
    busy = true;
    try {
      settings = await api.updateSettings({
        max_concurrent_downloads: settings.max_concurrent_downloads,
        default_max_conns_per_download: settings.default_max_conns_per_download,
        overwrite_existing: settings.overwrite_existing,
      });
      message = { text: "Saved.", ok: true };
    } catch (err) {
      message = { text: onError(err), ok: false };
    } finally {
      busy = false;
    }
  }
</script>

<Dialog title="Settings" width={420} {onClose}>
  <form class="stack" onsubmit={save}>
    {#if settings}
      <p class="hint">Destination: <span class="mono">{settings.default_dest_dir}</span> (set on the server)</p>
      <div class="grid2">
        <label class="field">
          Downloads at the same time
          <input type="number" min="1" max="32" required bind:value={settings.max_concurrent_downloads} />
        </label>
        <label class="field">
          Connections per download
          <input type="number" min="1" max="16" required bind:value={settings.default_max_conns_per_download} />
        </label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={settings.overwrite_existing} /> Overwrite existing files</label>
    {:else if !message}
      <p class="hint">Loading…</p>
    {/if}
    {#if message}<p class="message" class:ok={message.ok} class:err={!message.ok} role="status">{message.text}</p>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Close</button>
      <button type="submit" class="btn primary" disabled={!settings || busy}>Save</button>
    </div>
  </form>
</Dialog>

<style>
  .hint {
    overflow-wrap: anywhere;
  }
</style>
