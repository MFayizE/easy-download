<script lang="ts">
  import type { CommandError, DownloadRow, RelinkView } from "../types";
  import Dialog from "./Dialog.svelte";

  let {
    open,
    row,
    onClose,
    onPickFile,
    onRelink,
  }: {
    open: boolean;
    row: DownloadRow | null;
    onClose: () => void;
    onPickFile: () => Promise<string | null>;
    onRelink: (id: string, newPath: string, verifyBlake3: boolean) => Promise<RelinkView>;
  } = $props();

  let chosenPath = $state("");
  let verifyBlake3 = $state(true);
  let busy = $state(false);
  let errorMsg = $state<string | null>(null);

  $effect(() => {
    if (open && row) {
      chosenPath = "";
      verifyBlake3 = true;
      busy = false;
      errorMsg = null;
    }
  });

  async function browse() {
    try {
      const p = await onPickFile();
      if (p) chosenPath = p;
    } catch {
      errorMsg = "Could not open the file picker.";
    }
  }

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!row || !chosenPath.trim()) return;
    busy = true;
    errorMsg = null;
    try {
      await onRelink(row.id, chosenPath.trim(), verifyBlake3);
      onClose();
    } catch (err) {
      const ce = err as CommandError;
      errorMsg = ce?.message ?? "Relink failed.";
    } finally {
      busy = false;
    }
  }
</script>

{#if open && row}
  <Dialog title="Relink Missing File" subtitle={row.filename} width={460} {onClose}>
    <form class="stack" onsubmit={submit}>
      <label class="field">
        <span>New file location</span>
        <div class="inline">
          <input type="text" data-autofocus bind:value={chosenPath} required placeholder="Select moved file…" />
          <button type="button" class="btn" onclick={browse}>Browse…</button>
        </div>
      </label>

      <label class="check">
        <input type="checkbox" bind:checked={verifyBlake3} />
        <span>Verify BLAKE3 checksum matches history before relinking</span>
      </label>

      {#if errorMsg}
        <div class="message err" role="alert">{errorMsg}</div>
      {/if}

      <div class="actions">
        <button type="button" class="btn" onclick={onClose} disabled={busy}>
          Cancel
        </button>
        <button type="submit" class="btn primary" disabled={busy || !chosenPath.trim()}>
          {busy ? "Relinking…" : "Relink"}
        </button>
      </div>
    </form>
  </Dialog>
{/if}
