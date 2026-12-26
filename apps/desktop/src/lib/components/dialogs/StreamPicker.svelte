<script lang="ts">
  import { messageOf } from "../../errors";
  import { formatBytes } from "../../format";
  import { api } from "../../ipc";
  import type { HeaderDto, StreamInspectView, StreamVariantView } from "../../types";

  let {
    url,
    headers,
    own,
    variantId = $bindable(),
    audioId = $bindable(),
    blocked = $bindable(false),
  }: {
    url: string;
    /** Read when the user asks for the qualities. */
    headers: () => HeaderDto[];
    own: false | { allowPrivateNetwork: boolean };
    variantId?: number | undefined;
    audioId?: number | undefined;
    /** The stream cannot be downloaded. */
    blocked?: boolean;
  } = $props();

  let found = $state<StreamInspectView | null>(null);
  let problem = $state<string | null>(null);
  let busy = $state(false);

  // What was found belongs to one address.
  $effect(() => {
    void url;
    return () => {
      found = null;
      problem = null;
      variantId = audioId = undefined;
      blocked = false;
    };
  });

  async function inspect() {
    const asked = url;
    busy = true;
    problem = null;
    try {
      const answer = await api.inspectStream({ url: asked, headers: headers(), ...own });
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
      busy = false;
    }
  }

  function describe(v: StreamVariantView): string {
    const size = v.height ? `${v.height}p` : v.width ? `${v.width} px wide` : "Unknown size";
    const rate = v.bandwidth ? `${(v.bandwidth / 1_000_000).toFixed(1)} Mbit/s` : "";
    return [size, rate, v.codecs, v.supported ? "" : "not supported"].filter(Boolean).join(" · ");
  }

  const length = $derived(
    found?.durationMs ? `${Math.round(found.durationMs / 60_000)} min` : null,
  );
</script>

<div class="stack" role="group" aria-label="Video stream">
  {#if found}
    <div class="grid2">
      {#if found.variants.length > 0}
        <label class="field">
          <span>Video quality</span>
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
    {#if length || found.estimatedBytes}
      <p class="hint">
        {[length, found.estimatedBytes && `about ${formatBytes(found.estimatedBytes)}`]
          .filter(Boolean)
          .join(" · ")}
      </p>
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
