<script lang="ts">
  import { onMount, untrack } from "svelte";
  import Icon from "../../brand/Icon.svelte";
  import { messageOf } from "../../errors";
  import { wishFor } from "../../extractChoice";
  import { canHavePassword, isArchive } from "../../fileKind";
  import { formatStateLabel } from "../../format";
  import { api } from "../../ipc";
  import { MAIN_QUEUE } from "../../queues";
  import { headersToSend, type HeaderDraft } from "../../requestHeaders";
  import {
    areMirrors,
    fileNameOf,
    isCurlCommand,
    isOneSite,
    isOwnNetwork,
    isVideoList,
    pageKind,
    readInput,
    splitHosts,
    type InputLine,
  } from "../../smartAdd";
  import { bpsOf } from "../../speedLimit";
  import type {
    AddUrlArgs,
    AddUrlResult,
    ChecksumAlgo,
    FolderChoice,
    PageVideo,
    QueueDto,
  } from "../../types";
  import Dialog from "../Dialog.svelte";
  import ExtractChoice from "../ExtractChoice.svelte";
  import ShareChoice from "../ShareChoice.svelte";
  import HeaderEditor from "./HeaderEditor.svelte";
  import StreamPicker from "./StreamPicker.svelte";

  let {
    initialText = "",
    queues = [],
    autoExtract = false,
    hasVideoHelper = true,
    onGetHelper,
    onClose,
    onAdded,
    onProblem,
  }: {
    /** Goes into the field. A later value is added below what is there. */
    initialText?: string;
    /** The named queues, beside the main one. */
    queues?: readonly QueueDto[];
    /** The settings extract every archive. */
    autoExtract?: boolean;
    /** yt-dlp is there, which finds the videos of pages. */
    hasVideoHelper?: boolean;
    onGetHelper?: () => void;
    onClose: () => void;
    onAdded: (added: AddUrlResult[]) => void;
    /** Something that belongs to an added download did not work. */
    onProblem?: (message: string) => void;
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
  let limitMb = $state<number | null>(null);
  /** The user allows addresses in the own network, which a public name can hide. */
  let ownAllowed = $state(false);
  let ftpAllowed = $state(false);
  let queue = $state(MAIN_QUEUE);
  let seedRatio = $state(0);
  let extractChosen = $state<boolean | null>(null);
  let password = $state("");
  let asMirrors = $state(false);
  let advancedOpen = $state(false);
  let variantId = $state<number>();
  let audioId = $state<number>();
  let streamBlocked = $state(false);
  /** Whether the user wants the video of this page, and not the page. */
  let videoWish = $state<{ url: string; on: boolean } | null>(null);
  let video = $state<PageVideo>();
  let wholeList = $state(false);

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
  let duplicateMatch = $state<{ filename: string; state: string } | undefined>();
  let closed = false;

  const isCurl = $derived(isCurlCommand(text));
  const lines = $derived(isCurl ? [] : readInput(text));
  const single = $derived(lines.length === 1 ? lines[0] : undefined);
  const stream = $derived(single?.kind === "stream" ? single : undefined);
  const good = $derived(lines.filter((l) => !l.problem));
  const isVideo = (line: InputLine) =>
    line === single && videoWish?.url === line.text ? videoWish.on : pageKind(line) === "video";
  const videos = $derived(good.filter(isVideo));
  const onePage = $derived(single && pageKind(single) ? single : undefined);
  // These belong to web links only: a torrent and a stream check their own parts. Without a link yet,
  // everything is there to fill in.
  const oneSite = $derived(lines.length === 0 || isOneSite(lines));
  const plainLinks = $derived(
    oneSite && videos.length === 0 && lines.every((l) => l.kind === "link"),
  );
  const ownTyped = $derived(good.some((l) => l.kind !== "magnet" && isOwnNetwork(l.text)));
  const own = $derived((ownTyped || ownAllowed) && { allowPrivateNetwork: true });
  const plainFtp = $derived(good.some((l) => /^ftp:/i.test(l.text)));
  const magnets = $derived(lines.filter((l) => l.kind === "magnet").length);
  const canPause = $derived(lines.length === 0 || magnets < lines.length);
  const hasFilename = $derived(
    !!single && !single.problem && single.kind !== "magnet" && videos.length === 0,
  );
  const sentHeaders = $derived(oneSite && videos.length === 0 ? headersToSend(headers) : []);
  const nameOf = (line: InputLine) =>
    (hasFilename && filename.trim()) || (line.kind === "link" && fileNameOf(line.text)) || "";
  const archives = $derived(good.map(nameOf).filter(isArchive));
  const extract = $derived(extractChosen ?? autoExtract);
  const canBeMirrors = $derived(good.length === lines.length && areMirrors(lines));
  const oneFile = $derived(canBeMirrors && asMirrors);

  const detected = $derived.by(() => {
    if (isCurl) return "curl command";
    if (single) {
      if (single.problem) return null;
      if (videos.length > 0) return "Video";
      return { link: "Link", stream: "Video stream", magnet: "Magnet link" }[single.kind];
    }
    if (lines.length === 0) return null;
    const bad = lines.length - good.length;
    return `${good.length} links${bad > 0 ? `, ${bad} not usable` : ""}`;
  });
  const action = $derived.by(() => {
    if (isCurl) return "Read command";
    return good.length > 1 && !oneFile ? `Add ${good.length} downloads` : "Add download";
  });

  $effect(() => {
    const more = initialText;
    if (!more) return;
    untrack(() => (text = text.trim() ? `${text.trimEnd()}\n${more}` : more));
  });

  $effect(() => {
    const candidate = single && !single.problem && single.kind === "link" ? single.text : null;
    duplicateMatch = undefined;
    if (!candidate) return;
    let stale = false;
    const timer = setTimeout(() => {
      void api
        .searchHistory({ query: candidate, limit: 3, offset: 0 })
        .then((res) => {
          if (stale) return;
          const exact = res.items.find((r) => r.url === candidate);
          duplicateMatch = exact && {
            filename: exact.filename,
            state: formatStateLabel(exact.state, exact.pauseReason, exact.errorCode),
          };
        })
        .catch(() => {});
    }, 250);
    return () => {
      stale = true;
      clearTimeout(timer);
    };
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

  /** Puts a new download in its queue, and says what to do with an archive. */
  async function finish({ id }: AddUrlResult, name: string) {
    const maxBps = bpsOf(limitMb);
    if (maxBps) await api.changeDownload(id, { maxBps });
    if (!startPaused && queue !== MAIN_QUEUE) await api.resumeDownload(id, false, queue);
    const wish = wishFor(name, { extract, usual: autoExtract, password });
    if (wish.extract === false) await api.workOnMedia(id, { kind: "stop" });
    else if (wish.extract) {
      await api.extractDownload({ id, ...(wish.password && { password: wish.password }) });
    }
  }

  async function addLine(line: InputLine): Promise<AddUrlResult> {
    const { text: url, kind } = line;
    const dest = destDir.trim() && { destDir: destDir.trim() };
    if (kind === "magnet") {
      return api.enqueueTorrent({ magnetOrTorrentB64: url, seedRatio, ...dest, ...own });
    }
    const shared = {
      url,
      // The queue decides when it starts.
      startPaused: startPaused || queue !== MAIN_QUEUE,
      ...(hasFilename && filename.trim() && { filename: filename.trim() }),
      ...(sentHeaders.length > 0 && { headers: sentHeaders }),
      ...own,
    };
    if (videos.includes(line)) {
      const chosen = line === onePage ? { ...video, all: wholeList && isVideoList(url) } : {};
      return api.enqueueStream({ ...shared, ...offeredFolder(), page: chosen });
    }
    if (kind === "stream") {
      return api.enqueueStream({
        ...shared,
        ...offeredFolder(),
        ...(variantId !== undefined && { variantId }),
        ...(audioId !== undefined && { audioId }),
      });
    }
    const args: AddUrlArgs = { ...shared, ...dest, ...(ftpAllowed && { allowPlaintextFtp: true }) };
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
    if (plainFtp && !ftpAllowed) {
      error = "Allow the unprotected connection first, or take the link out.";
      return;
    }
    if (videos.length > 0 && !hasVideoHelper) {
      error = "Set up the helper for videos first.";
      return;
    }
    busy = true;
    const added: AddUrlResult[] = [];
    const failed: typeof refused = [];
    let problem = "";
    const keep = async (result: AddUrlResult, name: string) => {
      added.push(result);
      try {
        await finish(result, name);
      } catch (err) {
        problem ||= messageOf(err, "The queue or the extraction could not be set.");
      }
    };
    if (oneFile) {
      const xmlOrUrl = lines.map((line) => line.text).join("\n");
      const dest = destDir.trim() && { destDir: destDir.trim() };
      try {
        await keep(await api.enqueueMetalink({ xmlOrUrl, ...dest, ...own }), lines[0] ? nameOf(lines[0]) : "");
      } catch (err) {
        busy = false;
        error = messageOf(err, "It could not be added.");
        return;
      }
    } else {
      for (const line of lines) {
        try {
          if (line.problem) throw { message: line.problem };
          await keep(await addLine(line), nameOf(line));
        } catch (err) {
          failed.push({ text: line.text, reason: messageOf(err, "It could not be added.") });
        }
      }
    }
    busy = false;
    if (problem) onProblem?.(`Added, but: ${problem}`);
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

<Dialog title="Add download" width={560} {onClose} onSubmit={() => void submit()}>
  <div class="field">
    <div class="label">
      <label for="add-input">Links</label>
      {#if detected}<span class="badge info" role="status">{detected}</span>{/if}
      <span class="files">
        <button
          type="button"
          class="btn ghost small"
          disabled={busy}
          onclick={() => void addFile(api.enqueueTorrentFile)}
        >
          Torrent file…
        </button>
        <button
          type="button"
          class="btn ghost small"
          disabled={busy}
          onclick={() => void addFile(api.enqueueMetalinkFile)}
        >
          Metalink file…
        </button>
      </span>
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
    <span id="add-hint" class="hint">
      One link in each line (Shift+Enter). Magnet links and curl commands work too, and
      part[01-24].rar stands for 24 links.
    </span>
  </div>

  {#if single?.problem}
    <p class="error">{single.problem}</p>
  {/if}
  {#if duplicateMatch}
    <p class="message warn" role="status">
      You have this link already: <strong>{duplicateMatch.filename}</strong>,
      {duplicateMatch.state.toLowerCase()}. You can still add it again.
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

  {#if ownTyped}
    <p class="hint">This address is in your own network, or on this computer.</p>
  {/if}
  {#if plainFtp}
    <label class="check">
      <input type="checkbox" bind:checked={ftpAllowed} />
      <span>
        Load it although ftp:// protects nothing: others on the way can read and change the file, and
        see the password.
      </span>
    </label>
  {/if}
  {#if canBeMirrors}
    <label class="check">
      <input type="checkbox" bind:checked={asMirrors} />
      <span>These links are the same file on several servers. Load it once, from all of them.</span>
    </label>
  {/if}

  {#if onePage}
    <label class="check">
      <input
        type="checkbox"
        checked={videos.length > 0}
        onchange={(e) => (videoWish = { url: onePage.text, on: e.currentTarget.checked })}
      />
      <span>Load the video of this page</span>
    </label>
  {/if}
  {#if videos.length > 0 && !hasVideoHelper}
    <div class="message warn" role="status">
      <span>Downdeck needs the free helper yt-dlp to find videos on pages.</span>
      <button type="button" class="btn small" onclick={onGetHelper}>Set it up…</button>
    </div>
  {:else if onePage && videos.length > 0}
    {#if isVideoList(onePage.text)}
      <label class="check">
        <input type="checkbox" bind:checked={wholeList} />
        <span>Load all videos of this list</span>
      </label>
    {/if}
    <StreamPicker
      page
      url={onePage.text}
      headers={() => []}
      {own}
      bind:video
      bind:blocked={streamBlocked}
      {onGetHelper}
    />
  {/if}
  {#if stream}
    <StreamPicker
      url={stream.text}
      headers={() => sentHeaders}
      {own}
      bind:variantId
      bind:audioId
      bind:blocked={streamBlocked}
    />
  {/if}

  {#if hasFilename}
    <label class="field">
      <span>File name <span class="optional">(optional)</span></span>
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
    <label for="add-dest">Folder <span class="optional">(optional)</span></label>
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

  {#if archives.length > 0}
    <ExtractChoice
      {extract}
      bind:password
      several={archives.length > 1 && !oneFile}
      withPassword={archives.some(canHavePassword)}
      onChange={(on) => (extractChosen = on)}
    />
  {/if}
  {#if magnets > 0}
    <ShareChoice bind:ratio={seedRatio} />
  {/if}
  {#if queues.length > 0 && !startPaused}
    <label class="field">
      <span>Queue</span>
      <select bind:value={queue}>
        <option value={MAIN_QUEUE}>Main queue</option>
        {#each queues as { id, name } (id)}<option value={id}>{name}</option>{/each}
      </select>
    </label>
  {/if}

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
      <label class="field">
        <span>Speed limit in MB/s <span class="optional">(optional)</span></span>
        <input type="number" min="0" step="any" bind:value={limitMb} placeholder="No limit" />
      </label>
      {#if plainLinks && lines.length < 2}
        <div class="field">
          <label for="add-checksum">Expected checksum <span class="optional">(optional)</span></label>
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
          <span>Allowed hosts <span class="optional">(optional)</span></span>
          <input
            bind:value={allowedHosts}
            type="text"
            placeholder="Any, for example: example.com, cdn.example.com"
            autocomplete="off"
            spellcheck="false"
          />
        </label>
      {/if}
      {#if videos.length > 0}
        <p class="hint">Headers are not sent for the video of a page.</p>
      {:else if oneSite}
        <HeaderEditor bind:headers />
      {:else if magnets < lines.length}
        <p class="hint">Headers can be sent when all links go to one website.</p>
      {/if}
      {#if !ownTyped}
        <label class="check">
          <input type="checkbox" bind:checked={ownAllowed} />
          <span>Allow a server in my own network, such as a NAS</span>
        </label>
      {/if}
    </div>
  </details>

  {#if error}<p class="message err" role="alert">{error}</p>{/if}

  {#snippet footer()}
    {#if canPause}
      <label class="check later">
        <input type="checkbox" bind:checked={startPaused} />
        <span>
          Start paused{magnets > 0 ? " (a magnet link always starts at once)" : ""}
        </span>
      </label>
    {/if}
    <button type="button" class="btn" onclick={onClose}>
      {addedCount > 0 ? "Close" : "Cancel"}
    </button>
    <button type="submit" class="btn primary" disabled={busy || streamBlocked}>
      {busy ? "Working…" : action}
    </button>
  {/snippet}
</Dialog>

<style>
  .label {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .files {
    display: flex;
    margin-left: auto;
  }
  .later {
    margin-right: auto;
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
