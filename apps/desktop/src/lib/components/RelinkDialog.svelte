<script lang="ts">
  import type { CommandError, DownloadRow, RelinkView } from "../types";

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
  <div class="scrim" role="presentation" onclick={onClose}>
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="relink-title"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => {
        if (e.key === "Escape") onClose();
      }}
    >
      <h2 id="relink-title">Relink Missing File</h2>
      <p class="sub">{row.filename}</p>

      <form onsubmit={submit}>
        <label class="field">
          <span>New file location</span>
          <div class="row">
            <input type="text" bind:value={chosenPath} required placeholder="Select moved file…" />
            <button type="button" class="btn secondary" onclick={browse}>Browse…</button>
          </div>
        </label>

        <label class="check">
          <input type="checkbox" bind:checked={verifyBlake3} />
          <span>Verify BLAKE3 checksum matches history before relinking</span>
        </label>

        {#if errorMsg}
          <div class="status err" role="alert">{errorMsg}</div>
        {/if}

        <div class="actions">
          <button type="button" class="btn secondary" onclick={onClose} disabled={busy}>
            Cancel
          </button>
          <button type="submit" class="btn primary" disabled={busy || !chosenPath.trim()}>
            {busy ? "Relinking…" : "Relink"}
          </button>
        </div>
      </form>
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
    width: min(460px, 92vw);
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
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 4px;
    margin-bottom: var(--sp-3);
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .row {
    display: flex;
    gap: var(--sp-2);
  }
  .row input {
    flex: 1;
    height: 30px;
    padding: 0 var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    color: var(--text-primary);
    font-size: var(--fs-sm);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
    margin-bottom: var(--sp-3);
    cursor: pointer;
  }
  .status.err {
    padding: var(--sp-2);
    border-radius: var(--radius-sm);
    font-size: var(--fs-xs);
    margin-bottom: var(--sp-3);
    background: var(--bg-subtle);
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
</style>
