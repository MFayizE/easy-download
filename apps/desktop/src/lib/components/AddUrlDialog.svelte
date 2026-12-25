<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Icon from "../brand/Icon.svelte";
  import { messageOf } from "../errors";
  import { api } from "../ipc";
  import { headersToSend, type HeaderDraft } from "../requestHeaders";
  import { isCurlCommand, isOneSite, readInput, splitHosts, type InputLine } from "../smartAdd";
  import type { AddUrlArgs, AddUrlResult, ChecksumAlgo, FolderChoice } from "../types";
  import Dialog from "./Dialog.svelte";
  import HeaderEditor from "./HeaderEditor.svelte";
  import StreamPicker from "./StreamPicker.svelte";

  let {
    initialText = "",
    onClose,
    onAdded,
  }: {
    /** Goes into the field. A later value is added below what is there. */
    initialText?: string;
    onClose: () => void;
    onAdded: (added: AddUrlResult[]) => void;
  } = $props();

  const MAX_RECENT = 5;
  const CHECKSUMS: { id: ChecksumAlgo; label: string }[] = [
    { id: "sha256", label: "SHA-256" },
    { id: "sha512", label: "SHA-512" },
    { id: "blake3", label: "BLAKE3" },
    { id: "md5", label: "MD5" },
  ];

  let text = $state("");
  let filename = $state("");
  let destDir = $state("");
  /** The same folder as Rust knows it. A typed folder has none. */
  let folder = $state<FolderChoice | null>(null);
  let recentFolders = $state<string[]>([]);
  // Header values may be secrets: they live only here, and only while the dialog is open.
  let headers = $state<HeaderDraft[]>([]);
  let checksumAlgo = $state<ChecksumAlgo>("sha256");
  let checksumHex = $state("");
  let allowedHosts = $state("");
  let startPaused = $state(false);
  let advancedOpen = $state(false);
  let variantId = $state<number>();
  let audioId = $state<number>();
  let streamBlocked = $state(false);

  let busy = $state(false);
  let error = $state<string | null>(null);
  /** The lines of a batch that were not added. */
  let refused = $state<{ text: string; reason: string }[]>([]);
  let addedCount = $state(0);
  /** Warnings of an imported `curl` command, which the user has to review. */
  let review = $state<string[] | null>(null);
  /** The address that the command gave: `review` is about this text only. */
  let readCommandAs = $state("");
  let inputEl = $state<HTMLTextAreaElement | null>(null);
  let duplicateMatch = $state<{ filename: string; state: string } | null>(null);
  let closed = false;

  const isCurl = $derived(isCurlCommand(text));
  const lines = $derived(isCurl ? [] : readInput(text));
  const single = $derived(lines.length === 1 ? lines[0] : undefined);
  const stream = $derived(single?.kind === "stream" ? single : undefined);
  const good = $derived(lines.filter((l) => !l.problem));
  // These belong to web links only: a torrent and a stream check their own parts.
  const oneSite = $derived(isOneSite(lines));
  const plainLinks = $derived(oneSite && lines.every((l) => l.kind === "link"));
  const canPause = $derived(lines.length === 0 || lines.some((l) => l.kind !== "magnet"));
  const hasFilename = $derived(!!single && !single.problem && single.kind !== "magnet");
  const sentHeaders = $derived(oneSite ? headersToSend(headers) : []);

  const detected = $derived.by(() => {
    if (isCurl) return "curl command";
    if (single) {
      if (single.problem) return null;
      return { link: "Link", stream: "Video stream", magnet: "Magnet link" }[single.kind];
    }
    if (lines.length === 0) return null;
    const bad = lines.length - good.length;
    return `${good.length} links${bad > 0 ? `, ${bad} not usable` : ""}`;
  });
  const action = $derived.by(() => {
    if (isCurl) return "Read command";
    return good.length > 1 ? `Add ${good.length} downloads` : "Add download";
  });

  $effect(() => {
    const more = initialText;
    if (!more) return;
    untrack(() => (text = text.trim() ? `${text.trimEnd()}\n${more}` : more));
  });

  $effect(() => {
    const candidate = single && !single.problem && single.kind === "link" ? single.text : null;
    if (!candidate) {
      duplicateMatch = null;
      return;
    }
    const timer = setTimeout(() => {
      void api
        .searchHistory({ query: candidate, limit: 3, offset: 0 })
        .then((res) => {
          if (closed) return;
          const exact = res.items.find((r) => r.url === candidate);
          duplicateMatch = exact ? { filename: exact.filename, state: exact.state } : null;
        })
        .catch(() => {
          duplicateMatch = null;
        });
    }, 250);
    return () => clearTimeout(timer);
  });

  onMount(() => {
    api.getRecentFolders().then(
      (found) => {
        if (!closed) recentFolders = found?.slice(0, MAX_RECENT) ?? [];
      },
      () => {},
    );
    return () => (closed = true);
  });

  /** Fills in the form from a `curl` command. The user still has to add the download. */
  async function importCurl(command: string) {
    error = null;
    busy = true;
    try {
      const found = await api.parseCurlCommand(command);
      if (closed) return;
      text = readCommandAs = found.url;
      filename = found.filename ?? "";
      headers = found.headers.map((h, i) => ({ key: i + 1, name: h.name, value: h.value }));
      advancedOpen = headers.length > 0;
      review = found.warnings;
      inputEl?.focus();
    } catch (err) {
      error = messageOf(err, "The curl command could not be read.");
    } finally {
      busy = false;
    }
  }

  function onpaste(e: ClipboardEvent) {
    const pasted = e.clipboardData?.getData("text") ?? "";
    if (!isCurlCommand(pasted)) return;
    e.preventDefault();
    void importCurl(pasted);
  }

  function onkeydown(e: KeyboardEvent) {
    if (e.key !== "Enter" || e.shiftKey || e.isComposing) return;
    e.preventDefault();
    void submit();
  }

  async function browse() {
    try {
      const { path } = await api.pickDirectory();
      if (!path) return;
      destDir = path;
      folder = "picked";
    } catch (err) {
      error = messageOf(err, "The folder picker could not be opened.");
    }
  }

  /** The folder for a file or a stream, where Rust takes no path from here. */
  function offeredFolder(): { folder?: FolderChoice } {
    if (!destDir.trim()) return {};
    if (folder === null) {
      throw { message: "Choose this folder with “Browse…” or from the recent ones." };
    }
    return { folder };
  }

  async function addLine({ text: url, kind }: InputLine): Promise<AddUrlResult> {
    const dest = destDir.trim() && { destDir: destDir.trim() };
    if (kind === "magnet") return api.enqueueTorrent({ magnetOrTorrentB64: url, ...dest });
    const shared = {
      url,
      startPaused,
      ...(hasFilename && filename.trim() && { filename: filename.trim() }),
      ...(sentHeaders.length > 0 && { headers: sentHeaders }),
    };
    if (kind === "stream") {
      return api.enqueueStream({
        ...shared,
        ...offeredFolder(),
        ...(variantId !== undefined && { variantId }),
        ...(audioId !== undefined && { audioId }),
      });
    }
    const args: AddUrlArgs = { ...shared, ...dest };
    if (plainLinks) {
      const hosts = splitHosts(allowedHosts);
      if (hosts.length > 0) args.allowedHosts = hosts;
      if (single && checksumHex.trim()) {
        args.expectedChecksum = { algo: checksumAlgo, hex: checksumHex.trim() };
      }
    }
    return api.addUrl(args);
  }

  async function submit() {
    if (busy) return;
    if (isCurl) return importCurl(text);
    error = null;
    refused = [];
    addedCount = 0;
    if (lines.length === 0) {
      error = "Enter a link first.";
      return;
    }
    busy = true;
    const added: AddUrlResult[] = [];
    const failed: typeof refused = [];
    for (const line of lines) {
      try {
        if (line.problem) throw { message: line.problem };
        added.push(await addLine(line));
      } catch (err) {
        failed.push({ text: line.text, reason: messageOf(err, "It could not be added.") });
      }
    }
    busy = false;
    if (added.length > 0) onAdded(added);
    if (failed.length === 0) {
      onClose();
    } else if (single) {
      error = failed[0]?.reason ?? null;
    } else {
      // The good ones are done; what is left can be corrected.
      refused = failed;
      addedCount = added.length;
      text = failed.map((r) => r.text).join("\n");
    }
  }

  async function addFile(enqueue: typeof api.enqueueTorrentFile) {
    error = null;
    busy = true;
    try {
      const { added } = await enqueue(offeredFolder().folder);
      if (!added) return;
      onAdded([added]);
      onClose();
    } catch (err) {
      error = messageOf(err, "The file could not be added.");
    } finally {
      busy = false;
    }
  }
</script>

<Dialog title="Add download" width={600} {onClose}>
  <form
    class="stack"
    onsubmit={(e) => {
      e.preventDefault();
      void submit();
    }}
  >
    <div class="field">
      <div class="label">
        <label for="add-input">Links, a magnet link or a curl command</label>
        {#if detected}<span class="badge info" role="status">{detected}</span>{/if}
      </div>
      <textarea
        id="add-input"
        bind:this={inputEl}
        bind:value={text}
        data-autofocus
        rows={Math.min(8, Math.max(2, text.split("\n").length))}
        placeholder="https://example.com/file.zip"
        autocomplete="off"
        autocapitalize="off"
        spellcheck="false"
        aria-describedby="add-hint"
        {onpaste}
        {onkeydown}
      ></textarea>
      <div class="files">
        <span id="add-hint" class="hint">One link per line (supports [01-24] batch wildcards). Shift+Enter starts a new line.</span>
        <button
          type="button"
          class="btn small"
          disabled={busy}
          onclick={() => void addFile(api.enqueueTorrentFile)}
        >
          <Icon name="torrent" size={16} />
          <span>Torrent file…</span>
        </button>
        <button
          type="button"
          class="btn small"
          disabled={busy}
          onclick={() => void addFile(api.enqueueMetalinkFile)}
        >
          <Icon name="link" size={16} />
          <span>Metalink file…</span>
        </button>
      </div>
    </div>

    {#if single?.problem}
      <p class="hint warn">{single.problem}</p>
    {/if}
    {#if duplicateMatch}
      <p class="message warn" role="status">
        Already in your downloads: <strong>{duplicateMatch.filename}</strong> ({duplicateMatch.state}).
        You can still add another copy below.
      </p>
    {/if}
    {#if refused.length > 0}
      <div class="message err" role="alert">
        <strong>
          {addedCount} added, {refused.length} not added. These are left:
        </strong>
        <ul>
          {#each refused as { text: line, reason } (line)}
            <li><span class="mono">{line}</span><br />{reason}</li>
          {/each}
        </ul>
      </div>
    {/if}
    {#if review && text === readCommandAs}
      <div class="message" role="status">
        Command read; nothing has been added yet. Check the fields, then choose “Add download”.
        {#if review.length > 0}
          <ul>
            {#each review as warning (warning)}<li>{warning}</li>{/each}
          </ul>
        {/if}
      </div>
    {/if}

    {#if stream}
      <StreamPicker
        url={stream.text}
        headers={() => sentHeaders}
        bind:variantId
        bind:audioId
        bind:blocked={streamBlocked}
      />
    {/if}

    {#if hasFilename}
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
    {/if}

    <div class="field">
      <label for="add-dest">Destination folder (optional)</label>
      <div class="inline">
        <input
          id="add-dest"
          bind:value={destDir}
          oninput={() => (folder = null)}
          type="text"
          placeholder="Default folder, or what the rules say"
          autocomplete="off"
          spellcheck="false"
        />
        <button type="button" class="btn" onclick={() => void browse()}>
          <Icon name="folder" size={16} />
          <span>Browse…</span>
        </button>
      </div>
      {#if recentFolders.length > 0}
        <div class="recent" role="group" aria-label="Recent folders">
          {#each recentFolders as path, recent (path)}
            <button
              type="button"
              class="btn small"
              title={path}
              aria-label={path}
              aria-pressed={destDir === path}
              onclick={() => {
                destDir = path;
                folder = { recent };
              }}
            >
              <span class="ellipsis">{path.split(/[\\/]/).filter(Boolean).at(-1) ?? path}</span>
            </button>
          {/each}
        </div>
      {/if}
    </div>

    <details class="advanced" bind:open={advancedOpen}>
      <summary>
        Advanced
        {#if sentHeaders.length > 0}
          <span class="badge">
            {sentHeaders.length} {sentHeaders.length === 1 ? "header" : "headers"}
          </span>
        {/if}
      </summary>
      <div class="stack">
        {#if canPause}
          <label class="check">
            <input type="checkbox" bind:checked={startPaused} />
            <span>
              Start paused{lines.some((l) => l.kind === "magnet")
                ? " (a magnet link always starts at once)"
                : ""}
            </span>
          </label>
        {/if}
        {#if plainLinks && single}
          <div class="field">
            <label for="add-checksum">Expected checksum (optional)</label>
            <div class="inline">
              <select bind:value={checksumAlgo} aria-label="Checksum algorithm">
                {#each CHECKSUMS as { id, label } (id)}<option value={id}>{label}</option>{/each}
              </select>
              <input
                id="add-checksum"
                class="mono hex"
                bind:value={checksumHex}
                type="text"
                placeholder="The download fails if it does not match"
                autocomplete="off"
                spellcheck="false"
              />
            </div>
          </div>
        {/if}
        {#if plainLinks}
          <label class="field">
            <span>Allowed hosts (optional)</span>
            <input
              bind:value={allowedHosts}
              type="text"
              placeholder="Any, for example: example.com, cdn.example.com"
              autocomplete="off"
              spellcheck="false"
            />
          </label>
        {/if}
        {#if oneSite}
          <HeaderEditor bind:headers />
        {:else if lines.length > 0}
          <p class="hint">Headers can be sent when all links go to one website.</p>
        {/if}
      </div>
    </details>

    {#if error}<p class="message err" role="alert">{error}</p>{/if}

    <div class="actions">
      <button type="button" class="btn" onclick={onClose}>
        {addedCount > 0 ? "Close" : "Cancel"}
      </button>
      <button type="submit" class="btn primary" disabled={busy || (!!stream && streamBlocked)}>
        {busy ? "Working…" : action}
      </button>
    </div>
  </form>
</Dialog>

<style>
  .label,
  .files {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
    min-height: 22px;
  }
  .files .hint {
    flex: 1;
  }
  .warn {
    color: var(--status-warning);
  }
  .recent {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-1);
  }
  .recent .btn {
    max-width: 160px;
  }
  .inline select {
    flex: 0 0 auto;
  }
  .hex {
    flex: 1;
  }
  ul {
    margin: var(--sp-1) 0 0;
    padding-left: var(--sp-4);
  }
</style>
