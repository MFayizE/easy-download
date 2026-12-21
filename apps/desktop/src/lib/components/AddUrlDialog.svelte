<script lang="ts">
  import Icon from "./Icon.svelte";

  let {
    open,
    initialUrl = "",
    onClose,
    onSubmit,
    onPickDirectory,
  }: {
    open: boolean;
    initialUrl?: string;
    onClose: () => void;
    onSubmit: (args: { url: string; destDir?: string; startPaused?: boolean }) => Promise<void>;
    onPickDirectory: () => Promise<string | null>;
  } = $props();

  let url = $state("");
  let destDir = $state("");
  let startPaused = $state(false);
  let error = $state<string | null>(null);
  let submitting = $state(false);
  let inputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (open) {
      url = initialUrl;
      error = null;
      submitting = false;
      queueMicrotask(() => inputEl?.focus());
    }
  });

  function handleKeydown(e: KeyboardEvent) {
    if (!open) return;
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  }

  async function pickFolder() {
    try {
      const picked = await onPickDirectory();
      if (picked) destDir = picked;
    } catch {
      error = "Could not open folder picker.";
    }
  }

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    const trimmed = url.trim();
    if (!trimmed) {
      error = "Enter a download URL (http/https/sftp/ftps/ftp/s3/hf/gh).";
      return;
    }
    if (!/^(https?|sftps?|ftps?|s3|hf|gh):\/\//i.test(trimmed)) {
      error = "Supported schemes: http://, https://, sftp://, ftps://, ftp://, s3://, hf://, gh://.";
      return;
    }
    error = null;
    submitting = true;
    try {
      const trimmedDest = destDir.trim();
      const payload: { url: string; destDir?: string; startPaused?: boolean } = {
        url: trimmed,
        startPaused,
      };
      if (trimmedDest) payload.destDir = trimmedDest;
      await onSubmit(payload);
      onClose();
    } catch (err) {
      const msg =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to enqueue download.";
      error = msg;
    } finally {
      submitting = false;
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div class="scrim" role="presentation" onclick={onClose}>
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="add-url-title"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
      onkeydown={(e) => e.stopPropagation()}
    >
      <div class="dialog-head">
        <h2 id="add-url-title">Add download URL</h2>
        <button type="button" class="icon-btn" aria-label="Close" onclick={onClose}>
          <Icon name="x" size={14} />
        </button>
      </div>

      <form onsubmit={submit}>
        <label class="field">
          <span>URL</span>
          <input
            bind:this={inputEl}
            bind:value={url}
            type="text"
            placeholder="https://, sftp://, ftps://, s3://, hf://, or gh://"
            autocomplete="off"
            spellcheck="false"
            required
          />
        </label>

        <label class="field">
          <span>Destination folder (optional)</span>
          <div class="row-input">
            <input
              bind:value={destDir}
              type="text"
              placeholder="Use daemon default"
              autocomplete="off"
            />
            <button type="button" class="btn secondary" onclick={pickFolder}>
              <Icon name="folder" size={14} />
              <span>Browse…</span>
            </button>
          </div>
        </label>

        <label class="checkbox">
          <input type="checkbox" bind:checked={startPaused} />
          <span>Start paused</span>
        </label>

        {#if error}
          <p class="error" role="alert">
            <Icon name="alert" size={14} />
            <span>{error}</span>
          </p>
        {/if}

        <div class="actions">
          <button type="button" class="btn secondary" onclick={onClose}>Cancel</button>
          <button type="submit" class="btn primary" disabled={submitting}>
            {submitting ? "Adding…" : "Add download"}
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
    align-items: flex-start;
    justify-content: center;
    padding-top: 12vh;
    z-index: 40;
  }
  .dialog {
    width: min(480px, 92vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
  }
  .dialog-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: var(--sp-3);
  }
  h2 {
    margin: 0;
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-sm);
    color: var(--text-secondary);
  }
  .row-input {
    display: flex;
    gap: var(--sp-2);
  }
  input[type="text"] {
    flex: 1;
    height: 28px;
    padding: 0 var(--sp-2);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-size: var(--fs-md);
  }
  .checkbox {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
    color: var(--text-primary);
  }
  .error {
    margin: 0;
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    font-size: var(--fs-sm);
    color: var(--status-danger);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--sp-2);
    margin-top: var(--sp-1);
  }
  .btn {
    height: 28px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    cursor: pointer;
    min-width: 24px;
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
  .btn:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .icon-btn {
    width: 24px;
    height: 24px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    background: transparent;
    border: var(--hairline) solid transparent;
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .icon-btn:hover {
    background: var(--bg-hover);
  }
</style>
