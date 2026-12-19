<script lang="ts">
  import type { CommandError, DownloadRow, RefreshView } from "../types";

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
  <div class="scrim" role="presentation" onclick={onClose}>
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="refresh-title"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <h2 id="refresh-title">Smart Refresh</h2>
      <p class="sub">{row.filename}</p>

      {#if success}
        <div class="status ok" role="status">
          Verified via <code>{success.verifiedBy}</code>. Download moved to
          <strong>{success.state}</strong>.
        </div>
        <div class="actions">
          <button type="button" class="btn primary" onclick={onClose}>Done</button>
        </div>
      {:else}
        <form onsubmit={submit}>
          <label class="field">
            <span>New download URL</span>
            <input type="url" bind:value={newUrl} required placeholder="https://..." />
          </label>
          <label class="field">
            <span>Referrer URL (optional)</span>
            <input type="url" bind:value={referrerUrl} placeholder="https://..." />
          </label>

          {#if errorMsg}
            <div class="status err" role="alert">{errorMsg}</div>
          {/if}

          <div class="actions">
            <button type="button" class="btn secondary" onclick={onClose} disabled={busy}>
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
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: var(--bg-overlay);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 60;
  }
  .dialog {
    width: min(480px, 92vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
  }
  h2 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .sub {
    margin: 0 0 var(--sp-3);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: var(--sp-3);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .field input {
    height: 30px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: var(--fs-sm);
  }
  .status {
    padding: var(--sp-2);
    border-radius: var(--radius-sm);
    font-size: var(--fs-xs);
    margin-bottom: var(--sp-3);
    border: var(--hairline) solid var(--line-hairline);
    background: var(--bg-subtle);
  }
  .status.ok {
    color: var(--status-success);
  }
  .status.err {
    color: var(--status-danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
  .btn {
    height: 28px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.secondary {
    background: var(--bg-subtle);
    border-color: var(--line-strong);
    color: var(--text-primary);
  }
  .btn.danger {
    background: var(--status-danger);
    color: var(--on-danger);
  }
</style>
