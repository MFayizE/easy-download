<script lang="ts">
  import type { CommandError, DownloadRow, RefreshView } from "../../types";
  import Dialog from "../Dialog.svelte";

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

  /** How the daemon made sure that it is the same file. */
  const CONTINUES: Partial<Record<string, string>> = {
    etag: "It is the same file. The download goes on where it stopped.",
    restart_from_zero: "The server cannot continue a download, so it starts again from 0.",
  };

  async function submit() {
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
        errorMsg = `This is not the same file.${detailReason} The part that you already have is kept.`;
      } else {
        errorMsg = ce?.message ?? "The new link could not be used.";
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
  <Dialog
    title="New link"
    subtitle={row.filename}
    {onClose}
    onSubmit={success ? onClose : () => void submit()}
  >
    {#if success}
      <p class="message ok" role="status">{CONTINUES[success.verifiedBy] ?? CONTINUES.etag}</p>
    {:else}
      <label class="field">
        <span>New address of the file</span>
        <input type="url" data-autofocus bind:value={newUrl} required placeholder="https://…" />
      </label>
      <label class="field">
        <span>Page with the link <span class="optional">(optional)</span></span>
        <input type="url" bind:value={referrerUrl} placeholder="https://…" />
        <span class="hint">Some websites give out the file only when they know this.</span>
      </label>
      {#if errorMsg}<p class="message err" role="alert">{errorMsg}</p>{/if}
    {/if}

    {#snippet footer()}
      {#if success}
        <button type="submit" class="btn primary">Done</button>
      {:else}
        <button type="button" class="btn" onclick={onClose} disabled={busy}>Cancel</button>
        {#if isConflict}
          <button type="button" class="btn danger" onclick={handleRestart} disabled={busy}>
            Restart from zero
          </button>
        {/if}
        <button type="submit" class="btn primary" disabled={busy}>
          {busy ? "Checking…" : "Check and continue"}
        </button>
      {/if}
    {/snippet}
  </Dialog>
{/if}
