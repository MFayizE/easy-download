<script lang="ts">
  import { headersToSend, type HeaderDraft } from "../requestHeaders";
  import type { AddUrlArgs, CurlImportView } from "../types";
  import HeaderEditor from "./HeaderEditor.svelte";
  import Icon from "./Icon.svelte";

  let {
    open,
    initialUrl = "",
    onClose,
    onSubmit,
    onPickDirectory,
    loadRecentFolders,
    onParseCurl,
  }: {
    open: boolean;
    initialUrl?: string;
    onClose: () => void;
    onSubmit: (args: AddUrlArgs) => Promise<void>;
    onPickDirectory: () => Promise<string | null>;
    loadRecentFolders?: () => Promise<string[]>;
    /** Reads a pasted `curl` command; nothing is added by it. */
    onParseCurl?: (command: string) => Promise<CurlImportView>;
  } = $props();

  let url = $state("");
  let destDir = $state("");
  let startPaused = $state(false);
  let error = $state<string | null>(null);
  let submitting = $state(false);
  let inputEl = $state<HTMLInputElement | null>(null);

  let filename = $state("");
  // Header values may be secrets: they live only here, and only while the dialog is open.
  let headers = $state<HeaderDraft[]>([]);
  let recentFolders = $state<string[]>([]);
  let curlOpen = $state(false);
  let curlText = $state("");
  let reviewing = $state(false);
  let warnings = $state<string[]>([]);
  /** Counts openings: an answer that arrives after the dialog was closed is dropped. */
  let session = 0;

  function forget() {
    session += 1;
    headers = [];
    curlText = "";
    curlOpen = false;
    reviewing = false;
    warnings = [];
    filename = "";
  }

  $effect(() => {
    if (!open) return;
    url = initialUrl;
    error = null;
    submitting = false;
    queueMicrotask(() => inputEl?.focus());
    void offerRecentFolders();
    return forget;
  });

  async function offerRecentFolders() {
    const current = session;
    recentFolders = [];
    const found = await loadRecentFolders?.().catch(() => []);
    if (session === current && found) recentFolders = found.slice(0, 5);
  }

  function messageOf(err: unknown, fallback: string): string {
    return err && typeof err === "object" && "message" in err
      ? String((err as { message: unknown }).message)
      : fallback;
  }

  /** Fills in the form from a `curl` command. The user still has to choose "Add download". */
  async function importCurl(command: string) {
    if (!onParseCurl || !command.trim()) return;
    const current = session;
    error = null;
    reviewing = false;
    try {
      const found = await onParseCurl(command);
      if (session !== current) return;
      url = found.url;
      filename = found.filename ?? "";
      headers = found.headers.map((h, i) => ({ key: i + 1, name: h.name, value: h.value }));
      warnings = found.warnings;
      curlText = "";
      curlOpen = false;
      reviewing = true;
      inputEl?.focus();
    } catch (err) {
      if (session === current) error = messageOf(err, "The curl command could not be read.");
    }
  }

  function handleUrlPaste(e: ClipboardEvent) {
    const text = e.clipboardData?.getData("text") ?? "";
    if (onParseCurl && /^\s*curl(\.exe)?\s/i.test(text)) {
      e.preventDefault();
      void importCurl(text);
    }
  }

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
    if (!/^(https?|sftp|ftps?|s3|hf|gh):\/\//i.test(trimmed)) {
      error = "Supported schemes: http://, https://, sftp://, ftps://, ftp://, s3://, hf://, gh://.";
      return;
    }
    error = null;
    submitting = true;
    try {
      const trimmedDest = destDir.trim();
      const payload: AddUrlArgs = { url: trimmed, startPaused };
      if (trimmedDest) payload.destDir = trimmedDest;
      if (filename.trim()) payload.filename = filename.trim();
      const list = headersToSend(headers);
      if (list.length > 0) payload.headers = list;
      await onSubmit(payload);
      onClose();
    } catch (err) {
      error = messageOf(err, "Failed to enqueue download.");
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
            onpaste={handleUrlPaste}
            type="text"
            placeholder="https://, sftp://, ftps://, s3://, hf://, or gh://"
            autocomplete="off"
            spellcheck="false"
            required
          />
        </label>

        {#if onParseCurl}
          <div class="field">
            <button
              type="button"
              class="btn secondary"
              aria-expanded={curlOpen}
              aria-controls="curl-import"
              onclick={() => (curlOpen = !curlOpen)}
            >
              Import cURL
            </button>
            {#if curlOpen}
              <div id="curl-import" class="field">
                <label class="field">
                  <span>Paste a command that a browser copied with “Copy as cURL”</span>
                  <textarea bind:value={curlText} rows="4" autocomplete="off" spellcheck="false"
                  ></textarea>
                </label>
                <button
                  type="button"
                  class="btn secondary"
                  disabled={!curlText.trim()}
                  onclick={() => void importCurl(curlText)}
                >
                  Read command
                </button>
              </div>
            {/if}
          </div>
        {/if}

        <div role="status" class="review" class:shown={reviewing}>
          {#if reviewing}
            <p>Command read; nothing has been added yet. Check the fields, then choose “Add download”.</p>
            {#if warnings.length > 0}
              <ul>
                {#each warnings as warning (warning)}
                  <li>{warning}</li>
                {/each}
              </ul>
            {/if}
          {/if}
        </div>

        <label class="field">
          <span>File name (optional)</span>
          <input
            bind:value={filename}
            type="text"
            placeholder="Use the server's name"
            autocomplete="off"
            spellcheck="false"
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

        {#if recentFolders.length > 0}
          <label class="field">
            <span>Recent folders</span>
            <select
              value={recentFolders.includes(destDir) ? destDir : ""}
              onchange={(e) => (destDir = e.currentTarget.value)}
            >
              <option value="">Choose a recent folder…</option>
              {#each recentFolders as folder (folder)}
                <option value={folder}>{folder}</option>
              {/each}
            </select>
          </label>
        {/if}

        <HeaderEditor bind:headers />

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
    padding-top: 8vh;
    z-index: 40;
  }
  .dialog {
    width: min(480px, 92vw);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-md);
    box-shadow: var(--shadow-popover);
    padding: var(--sp-4);
    max-height: 84vh;
    overflow-y: auto;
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
  select,
  textarea {
    padding: 0 var(--sp-2);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    color: var(--text-primary);
    font-size: var(--fs-md);
  }
  select {
    height: 28px;
  }
  textarea {
    padding: var(--sp-1) var(--sp-2);
    resize: vertical;
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
  }
  .field > .btn {
    align-self: flex-start;
  }
  .review.shown {
    padding: var(--sp-2);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    font-size: var(--fs-sm);
  }
  .review p,
  .review ul {
    margin: 0;
  }
  .review ul {
    margin-top: var(--sp-1);
    padding-left: var(--sp-4);
    color: var(--status-warning);
  }
  .field > input[type="text"] {
    flex: none;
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
    /* Stays in view when the window is lower than the form. */
    position: sticky;
    bottom: calc(-1 * var(--sp-4));
    margin: 0 0 calc(-1 * var(--sp-4));
    padding: var(--sp-2) 0 var(--sp-4);
    background: var(--bg-surface);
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
