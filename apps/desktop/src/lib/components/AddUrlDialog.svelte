<script lang="ts">
  import { headersToSend, type HeaderDraft } from "../requestHeaders";
  import type { AddUrlArgs, CurlImportView } from "../types";
  import Dialog from "./Dialog.svelte";
  import HeaderEditor from "./HeaderEditor.svelte";
  import Icon from "../brand/Icon.svelte";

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
      error = "Enter a download URL (http or https).";
      return;
    }
    if (!/^https?:\/\//i.test(trimmed)) {
      error = "Only http:// and https:// URLs can be added here.";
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

{#if open}
  <Dialog title="Add download URL" {onClose}>
    <form class="stack" onsubmit={submit}>
      <label class="field">
        <span>URL</span>
        <input
          bind:this={inputEl}
          data-autofocus
          bind:value={url}
          onpaste={handleUrlPaste}
          type="text"
          placeholder="https://example.com/file.zip"
          autocomplete="off"
          spellcheck="false"
          required
        />
      </label>

      {#if onParseCurl}
        <div class="field">
          <button
            type="button"
            class="btn"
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
                class="btn"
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
        <div class="inline">
          <input
            bind:value={destDir}
            type="text"
            placeholder="Use daemon default"
            autocomplete="off"
          />
          <button type="button" class="btn" onclick={pickFolder}>
            <Icon name="folder" size={16} />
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

      <label class="check">
        <input type="checkbox" bind:checked={startPaused} />
        <span>Start paused</span>
      </label>

      {#if error}
        <p class="message err" role="alert">{error}</p>
      {/if}

      <div class="actions">
        <button type="button" class="btn" onclick={onClose}>Cancel</button>
        <button type="submit" class="btn primary" disabled={submitting}>
          {submitting ? "Adding…" : "Add download"}
        </button>
      </div>
    </form>
  </Dialog>
{/if}

<style>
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
</style>
