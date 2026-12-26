<script lang="ts">
  import { messageOf } from "../../errors";
  import { formatBytes } from "../../format";
  import { api } from "../../ipc";
  import type { HeaderDto, PageVideo, StreamInspectView, StreamVariantView } from "../../types";

  let {
    url,
    page = false,
    headers,
    own,
    variantId = $bindable(),
    audioId = $bindable(),
    video = $bindable(),
    blocked = $bindable(false),
    onGetHelper,
  }: {
    url: string;
    /** The address is a page with a video. It is read at once. */
    page?: boolean;
    /** Read when the user asks for the qualities. */
    headers: () => HeaderDto[];
    own: false | { allowPrivateNetwork: boolean };
    variantId?: number | undefined;
    audioId?: number | undefined;
    /** What was chosen on a page. */
    video?: PageVideo | undefined;
    /** The stream cannot be downloaded. */
    blocked?: boolean;
    onGetHelper?: (() => void) | undefined;
  } = $props();

  /** The user may still be typing. */
  const PAGE_DELAY_MS = 600;

  let found = $state<StreamInspectView | null>(null);
  let problem = $state<string | null>(null);
  let busy = $state(false);

  // What was found belongs to one address.
  $effect(() => {
    void url;
    const timer = page ? setTimeout(() => void inspect(), PAGE_DELAY_MS) : undefined;
    return () => {
      clearTimeout(timer);
      found = null;
      problem = null;
      variantId = audioId = undefined;
      blocked = false;
    };
  });

  $effect(() => {
    const format = found?.variants.find((v) => v.id === variantId)?.format;
    video = page ? { format, title: found?.title } : undefined;
  });

  async function inspect() {
    const asked = url;
    busy = true;
    problem = null;
    try {
      const answer = await api.inspectStream({
        url: asked,
        headers: headers(),
        ...own,
        ...(page && { page }),
      });
      if (asked !== url) return;
      blocked = !answer.supported;
      if (answer.supported) {
        found = answer;
        variantId = answer.variants.find((v) => v.supported)?.id;
        audioId = (answer.audio.find((a) => a.default) ?? answer.audio[0])?.id;
      } else {
        problem = answer.drmProtected
          ? "This stream is protected (DRM). Downdeck does not download protected streams."
          : (answer.reason ?? "This stream cannot be downloaded.");
      }
    } catch (err) {
      if (asked === url) problem = messageOf(err, "The stream could not be read.");
    } finally {
      if (asked === url) busy = false;
    }
  }

  function describe(v: StreamVariantView): string {
    if (v.label) return [v.label, v.bytes && formatBytes(v.bytes)].filter(Boolean).join(" · ");
    const size = v.height ? `${v.height}p` : v.width ? `${v.width} px wide` : "Unknown size";
    const rate = v.bandwidth ? `${(v.bandwidth / 1_000_000).toFixed(1)} Mbit/s` : "";
    return [size, rate, v.codecs, v.supported ? "" : "not supported"].filter(Boolean).join(" · ");
  }

  const length = $derived(
    found?.durationMs ? `${Math.max(1, Math.round(found.durationMs / 60_000))} min` : null,
  );
</script>

<div class="stack" role="group" aria-label={page ? "Video" : "Video stream"}>
  {#if found}
    <div class="grid2">
      {#if found.variants.length > 0}
        <label class="field">
          <span>{page ? "Quality" : "Video quality"}</span>
          <select bind:value={variantId}>
            {#each found.variants as v (v.id)}
              <option value={v.id} disabled={!v.supported}>{describe(v)}</option>
            {/each}
          </select>
        </label>
      {/if}
      {#if found.audio.length > 0}
        <label class="field">
          <span>Audio</span>
          <select bind:value={audioId}>
            {#each found.audio as a (a.id)}
              <option value={a.id}>{a.name}{a.language ? ` (${a.language})` : ""}</option>
            {/each}
          </select>
        </label>
      {/if}
    </div>
    {#if found.title || length || found.estimatedBytes}
      <p class="hint">
        {[
          found.title,
          length,
          found.estimatedBytes && `about ${formatBytes(found.estimatedBytes)}`,
        ]
          .filter(Boolean)
          .join(" · ")}
      </p>
    {/if}
    {#if found.needsFfmpeg}
      <p class="hint">
        Better qualities need the free helper FFmpeg.
        <button type="button" class="btn small" onclick={onGetHelper}>Set it up…</button>
      </p>
    {/if}
  {:else if page}
    {#if !problem}
      <p class="hint" role="status">Looking for the video. You can add it already: Downdeck takes the best quality.</p>
    {/if}
  {:else}
    <div class="inline">
      <button type="button" class="btn" disabled={busy} onclick={() => void inspect()}>
        {busy ? "Reading stream…" : "Inspect stream"}
      </button>
      <span class="hint">Choose the quality. Without this, Downdeck takes the best one.</span>
    </div>
  {/if}
  {#if problem}<p class="message err" role="alert">{problem}</p>{/if}
</div>
