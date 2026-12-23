<script lang="ts">
  import { api } from "../ipc";
  import type { SidecarStatusDto, SidecarUpdateDto } from "../types";
  import MediaToolsDialog from "./MediaToolsDialog.svelte";

  let rows = $state<SidecarStatusDto[]>([]);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let notice = $state<string | null>(null);
  let ffmpegVariant = $state<"lgpl" | "gpl">("lgpl");
  let acceptedByName = $state<Record<string, boolean>>({});
  let setupOpen = $state(false);
  let updates = $state<Record<string, SidecarUpdateDto>>({});

  /** The tools the setup dialog would install; empty when both are in place. */
  const missing = $derived(
    rows
      .filter((r) => r.managed_install && (!r.installed || r.below_minimum))
      // Deno is only one of two possible runtimes.
      .filter((r) => r.name !== "deno" || !rows.some((n) => n.name === "node" && n.installed && !n.below_minimum))
      .map((r) => r.name),
  );

  const megabytes = (bytes: number) => `${Math.round(bytes / 1_000_000)} MB`;

  async function refresh() {
    busy = true;
    errorMsg = null;
    try {
      rows = await api.listSidecars();
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? "Could not load sidecar status.";
    } finally {
      busy = false;
    }
  }

  $effect(() => {
    void refresh();
  });

  async function onApproveBrowse(name: string) {
    errorMsg = null;
    notice = null;
    if (name === "ffmpeg" && !acceptedByName[name]) {
      errorMsg = "Please confirm the license disclosure before approving FFmpeg.";
      return;
    }
    try {
      const picked = await api.pickFile();
      if (!picked.path) return;
      busy = true;
      await api.approveSidecarPath({
        name,
        path: picked.path,
        variant: name === "ffmpeg" ? ffmpegVariant : "upstream",
      });
      notice = `Approved and SHA-256 pinned ${name}.`;
      await refresh();
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? `Could not approve ${name}.`;
    } finally {
      busy = false;
    }
  }

  /** Runs one action and shows its result; the list is read again either way. */
  async function act(failed: string, action: () => Promise<string>) {
    busy = true;
    errorMsg = null;
    notice = null;
    let problem: string | null = null;
    try {
      notice = await action();
    } catch (err) {
      problem = (err as { message?: string } | null)?.message ?? failed;
    }
    await refresh();
    errorMsg = problem ?? errorMsg;
  }

  /** Only called from the accept button of the setup dialog. */
  async function onSetupAccepted() {
    const names = missing;
    setupOpen = false;
    await act("Could not install the media tools.", async () => {
      for (const name of names) {
        await api.installSidecar({ name, variant: "upstream", licenseAccepted: true });
      }
      return `Installed and verified ${names.join(" and ")}.`;
    });
  }

  async function onCheckUpdate(name: string) {
    await act(`Could not check ${name} for updates.`, async () => {
      const found = await api.checkSidecarUpdate(name);
      updates = { ...updates, [name]: found };
      return found.update_available
        ? `${name} ${found.latest} is available.`
        : `${name} is up to date.`;
    });
  }

  async function onInstallUpdate(name: string, version: string) {
    await act(`Could not update ${name}.`, async () => {
      await api.installSidecar({ name, variant: "upstream", licenseAccepted: true, version });
      updates = Object.fromEntries(Object.entries(updates).filter(([n]) => n !== name));
      return `Updated ${name} to ${version}.`;
    });
  }

  async function onRollback(name: string) {
    await act(`Could not roll back ${name}.`, async () => {
      const now = await api.rollbackSidecar(name);
      updates = Object.fromEntries(Object.entries(updates).filter(([n]) => n !== name));
      return `${name} is back on ${now.version ?? "the previous version"}.`;
    });
  }

  async function onRemove(name: string) {
    busy = true;
    errorMsg = null;
    notice = null;
    try {
      await api.removeSidecar(name);
      notice = `Removed ${name} pin.`;
      await refresh();
    } catch (err) {
      errorMsg = (err as { message?: string } | null)?.message ?? `Could not remove ${name}.`;
    } finally {
      busy = false;
    }
  }
</script>

<div class="sidecars-panel">
  <p class="hint">
    Optional external tools are never bundled in EASY DOWNLOAD. Every binary is SHA-256 pinned and
    verified before execution.
  </p>

  <div class="setup">
    <div>
      <strong>Saving from video sites</strong>
      <p class="hint">
        HLS and DASH streams are saved by the built-in engine and need no extra tools. Other video
        sites need <span class="mono">yt-dlp</span> and a JavaScript runtime.
      </p>
    </div>
    {#if missing.length > 0}
      <button type="button" class="btn" disabled={busy} onclick={() => (setupOpen = true)}>
        Set up…
      </button>
    {:else if rows.length > 0}
      <span class="badge installed">Ready</span>
    {/if}
  </div>

  {#if errorMsg}
    <p class="banner danger" role="alert">{errorMsg}</p>
  {/if}
  {#if notice}
    <p class="banner ok" role="status">{notice}</p>
  {/if}

  <div class="cards">
    {#each rows as row (row.name)}
      <div class="card">
        <div class="head">
          <div>
            <strong>{row.name}</strong>
            <span class="badge" class:installed={row.installed}>
              {row.installed ? "Pinned" : "Not installed"}
            </span>
            {#if row.version}<span class="version mono">{row.version}</span>{/if}
          </div>
          <div class="actions">
            <button
              type="button"
              class="btn"
              disabled={busy}
              onclick={() => void onApproveBrowse(row.name)}
            >
              Browse & approve…
            </button>
            {#if row.installed && row.managed_install}
              {@const update = updates[row.name]}
              {#if update?.update_available}
                <button
                  type="button"
                  class="btn"
                  disabled={busy}
                  onclick={() => void onInstallUpdate(row.name, update.latest)}
                >
                  Install update {update.latest} ({megabytes(update.download_bytes)})
                </button>
              {:else}
                <button
                  type="button"
                  class="btn"
                  disabled={busy}
                  onclick={() => void onCheckUpdate(row.name)}
                >
                  Check for update
                </button>
              {/if}
            {/if}
            {#if row.previous_version}
              <button
                type="button"
                class="btn"
                disabled={busy}
                onclick={() => void onRollback(row.name)}
              >
                Roll back to {row.previous_version}
              </button>
            {/if}
            {#if row.installed}
              <button
                type="button"
                class="btn"
                disabled={busy}
                onclick={() => void onRemove(row.name)}
              >
                Remove
              </button>
            {/if}
          </div>
        </div>
        <p class="disclosure">{row.license_disclosure}</p>
        {#if row.below_minimum}
          <p class="disclosure warn">
            Not used: version {row.minimum_version} or newer is needed.
          </p>
        {/if}
        {#if row.name === "ffmpeg"}
          <div class="variant-row">
            <label>
              <span>Variant</span>
              <select bind:value={ffmpegVariant}>
                <option value="lgpl">LGPLv2.1+ (default)</option>
                <option value="gpl">GPLv3 (opt-in)</option>
              </select>
            </label>
            <label class="consent">
              <input
                type="checkbox"
                checked={Boolean(acceptedByName[row.name])}
                onchange={(e) => {
                  acceptedByName = {
                    ...acceptedByName,
                    [row.name]: (e.currentTarget as HTMLInputElement).checked,
                  };
                }}
              />
              <span>I accept the {ffmpegVariant.toUpperCase()} external sidecar disclosure</span>
            </label>
          </div>
        {/if}
        {#if row.installed && row.path}
          <div class="meta mono">{row.path}</div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<MediaToolsDialog
  open={setupOpen}
  onDecline={() => (setupOpen = false)}
  onAccept={() => void onSetupAccepted()}
/>

<style>
  .setup {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 12px;
    font-size: 13px;
  }
  .version {
    margin-left: 6px;
    font-size: 11px;
    color: var(--text-secondary);
  }
  .disclosure.warn {
    color: var(--status-danger);
  }
  .sidecars-panel {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .hint {
    margin: 0;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .cards {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .card {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    background: var(--bg-app);
  }
  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .badge {
    margin-left: 6px;
    font-size: 11px;
    padding: 1px 6px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
  }
  .badge.installed {
    color: var(--status-ok);
    border-color: var(--status-ok);
  }
  .disclosure {
    margin: 0;
    font-size: 12px;
    color: var(--text-secondary);
  }
  .variant-row {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    align-items: center;
    font-size: 12px;
  }
  .consent {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: 6px;
  }
  .meta {
    font-size: 11px;
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .btn {
    padding: 4px 10px;
    font-size: 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    cursor: pointer;
  }
  .banner {
    margin: 0;
    padding: 6px 10px;
    font-size: 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
  }
  .banner.danger {
    color: var(--status-danger);
    border-color: var(--status-danger);
  }
  .banner.ok {
    color: var(--status-ok);
    border-color: var(--status-ok);
  }
  .mono {
    font-family: var(--font-mono);
  }
</style>
