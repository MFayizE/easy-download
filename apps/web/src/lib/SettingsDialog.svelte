<script lang="ts">
  import { api } from "./api";
  import type { SettingsView } from "./types";

  let { onClose, onError }: { onClose: () => void; onError: (e: unknown) => string } = $props();

  let settings = $state<SettingsView | null>(null);
  let message = $state<string | null>(null);
  let busy = $state(false);

  $effect(() => {
    void api.settings().then(
      (s) => (settings = s),
      (e) => (message = onError(e)),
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
      message = "Saved.";
    } catch (err) {
      message = onError(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="overlay" role="presentation" onclick={onClose} onkeydown={(e) => e.key === "Escape" && onClose()}>
  <div class="dialog" role="dialog" aria-modal="true" aria-label="Settings" tabindex="-1" onclick={(e) => e.stopPropagation()} onkeydown={(e) => e.stopPropagation()}>
    <form class="stack" onsubmit={save}>
    <h2>Settings</h2>
    {#if settings}
      <p class="muted">Destination: <span class="mono">{settings.default_dest_dir}</span> (set on the server)</p>
      <label for="s-conc">Maximum concurrent downloads</label>
      <input id="s-conc" type="number" min="1" max="32" bind:value={settings.max_concurrent_downloads} />
      <label for="s-conns">Connections per download</label>
      <input id="s-conns" type="number" min="1" max="16" bind:value={settings.default_max_conns_per_download} />
      <label class="check"><input type="checkbox" bind:checked={settings.overwrite_existing} /> Overwrite existing files</label>
    {:else if !message}
      <p class="muted">Loading…</p>
    {/if}
    {#if message}<p role="status">{message}</p>{/if}
    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>Close</button>
      <button type="submit" class="btn primary" disabled={!settings || busy}>Save</button>
    </div>
    </form>
  </div>
</div>

<style>
  .stack {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .overlay {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: grid;
    place-items: center;
    z-index: 10;
  }
  .dialog {
    width: min(420px, calc(100vw - 24px));
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: var(--fs-lg);
  }
  .check {
    display: flex;
    gap: var(--sp-2);
    align-items: center;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
</style>
