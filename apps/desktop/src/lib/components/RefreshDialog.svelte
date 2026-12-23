<script lang="ts">
  import type { CommandError, DownloadRow, RefreshView } from "../types";
  import Dialog from "./Dialog.svelte";

  let {
    open,
    row,
    onClose,
    onRefresh,
    onRestartFromZero,
  }: {
    open: boolean;
    row: DownloadRow | null;
    onClose: () => void;
    onRefresh: (id: string, newUrl: string, referrerUrl?: string) => Promise<RefreshView>;
    onRestartFromZero: (id: string) => Promise<void>;
  } = $props();

  let newUrl = $state("");
  let referrerUrl = $state("");
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);
  let isConflict = $state(false);
  let success = $state<RefreshView | null>(null);

  $effect(() => {
    if (open && row) {
      newUrl = row.url;
      referrerUrl = "";
      errorMsg = null;
      isConflict = false;
      success = null;
      busy = false;
    }
  });

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!row || !newUrl.trim()) return;
    busy = true;
    errorMsg = null;
    isConflict = false;
    try {
      const ref = referrerUrl.trim() || undefined;
      success = await onRefresh(row.id, newUrl.trim(), ref);
    } catch (err) {
      const ce = err as CommandError;
      if (
        ce?.status === 409 ||
        ce?.code === "RefreshIdentityMismatch" ||
        ce?.code === "RemoteFileChanged"
      ) {
        isConflict = true;
        const detailReason = ce?.message?.trim() ? ` Reason: ${ce.message}` : "";
        errorMsg = `The remote file changed (ETag or Block-0 hash mismatch).${detailReason} Existing partial data was kept safely in Awaiting Refresh.`;
      } else {
        errorMsg = ce?.message ?? "Smart Refresh failed.";
      }
    } finally {
      busy = false;
    }
  }

  async function handleRestart() {
    if (!row) return;
    busy = true;
    errorMsg = null;
    try {
      await onRestartFromZero(row.id);
      onClose();
    } catch (err) {
      const ce = err as CommandError;
      errorMsg = ce?.message ?? "Could not restart download.";
    } finally {
      busy = false;
    }
  }
</script>

{#if open && row}
  <Dialog title="Smart Refresh" subtitle={row.filename} {onClose}>
    {#if success}
      <div class="message ok" role="status">
        Verified via <code>{success.verifiedBy}</code>. Download moved to
        <strong>{success.state}</strong>.
      </div>
      <div class="actions">
        <button type="button" class="btn primary" onclick={onClose}>Done</button>
      </div>
    {:else}
      <form class="stack" onsubmit={submit}>
        <label class="field">
          <span>New download URL</span>
          <input type="url" data-autofocus bind:value={newUrl} required placeholder="https://..." />
        </label>
        <label class="field">
          <span>Referrer URL (optional)</span>
          <input type="url" bind:value={referrerUrl} placeholder="https://..." />
        </label>

        {#if errorMsg}
          <div class="message err" role="alert">{errorMsg}</div>
        {/if}

        <div class="actions">
          <button type="button" class="btn" onclick={onClose} disabled={busy}>
            Cancel
          </button>
          {#if isConflict}
            <button
              type="button"
              class="btn danger"
              onclick={handleRestart}
              disabled={busy}
            >
              Restart from zero
            </button>
          {/if}
          <button type="submit" class="btn primary" disabled={busy || !newUrl.trim()}>
            {busy ? "Verifying…" : "Verify & Refresh"}
          </button>
        </div>
      </form>
    {/if}
  </Dialog>
{/if}
