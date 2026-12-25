<script lang="ts">
  import { api } from "./api";
  import Dialog from "./components/Dialog.svelte";
  import type { SettingsView } from "./types";

  let { onClose, onError }: { onClose: () => void; onError: (e: unknown) => string } = $props();

  const MB = 1_000_000;
  let settings = $state<SettingsView | null>(null);
  /** Empty for no limit. */
  let limitMb = $state<number | null>(null);
  let message = $state<{ text: string; ok: boolean } | null>(null);
  let busy = $state(false);

  function show(next: SettingsView) {
    settings = next;
    limitMb = next.global_max_bps ? next.global_max_bps / MB : null;
  }

  $effect(() => {
    void api.settings().then(show, (e) => (message = { text: onError(e), ok: false }));
  });

  async function save() {
    if (!settings || busy) return;
    busy = true;
    message = null;
    try {
      show(
        await api.updateSettings({
          max_concurrent_downloads: settings.max_concurrent_downloads,
          default_max_conns_per_download: settings.default_max_conns_per_download,
          overwrite_existing: settings.overwrite_existing,
          global_max_bps: limitMb ? Math.round(limitMb * MB) : null,
        }),
      );
      message = { text: "Saved.", ok: true };
    } catch (err) {
      message = { text: onError(err), ok: false };
    } finally {
      busy = false;
    }
  }
</script>

<Dialog title="Settings of this server" width={460} {onClose} onSubmit={() => void save()}>
  {#if settings}
    <div class="grid2">
      <label class="field">
        <span>Speed limit in MB/s</span>
        <input type="number" min="0.1" step="any" placeholder="No limit" bind:value={limitMb} />
      </label>
      <label class="field">
        <span>Downloads at the same time</span>
        <input type="number" min="1" max="32" required bind:value={settings.max_concurrent_downloads} />
      </label>
      <label class="field">
        <span>Connections per download</span>
        <input
          type="number"
          min="1"
          max="16"
          required
          bind:value={settings.default_max_conns_per_download}
        />
      </label>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={settings.overwrite_existing} /> Overwrite existing files
    </label>
    <p class="hint">Files go to {settings.default_dest_dir}. This folder is set on the server itself.</p>
  {:else if !message}
    <p class="hint">Loading…</p>
  {/if}
  {#if message}
    <p class="message" class:ok={message.ok} class:err={!message.ok} role="status">{message.text}</p>
  {/if}
  {#snippet footer()}
    <button type="button" class="btn" onclick={onClose}>Close</button>
    <button type="submit" class="btn primary" disabled={!settings || busy}>Save</button>
  {/snippet}
</Dialog>

<style>
  .grid2 {
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
  }
  .hint {
    overflow-wrap: anywhere;
  }
</style>
