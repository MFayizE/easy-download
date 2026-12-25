<script lang="ts">
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { audioLabel, STREAM_FAILURE_TEXT, variantLabel, type StreamFailure } from "../../src/lib/streamPicker";
  import type { DetectedStream, StreamInspectionInfo } from "../../src/lib/streamSniffer";

  let {
    streams,
    initialUrl,
    onInspect,
    onSend,
    onClose,
  }: {
    /** HLS and DASH streams of the tab, newest first. */
    streams: DetectedStream[];
    initialUrl: string;
    onInspect: (
      stream: DetectedStream,
    ) => Promise<{ inspection?: StreamInspectionInfo; error?: StreamFailure }>;
    onSend: (
      stream: DetectedStream,
      choice: { variantId?: number; audioId?: number },
    ) => Promise<StreamFailure | null>;
    onClose: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let url = $state(initialUrl);
  let inspection = $state<StreamInspectionInfo | null>(null);
  let failure = $state<StreamFailure | null>(null);
  let loading = $state(false);
  let sending = $state(false);
  let sent = $state(false);
  let variantId = $state("");
  let audioId = $state("");
  let request = 0;

  const stream = $derived(streams.find((s) => s.url === url));

  async function load(target: DetectedStream | undefined): Promise<void> {
    const mine = ++request;
    inspection = null;
    failure = null;
    sent = false;
    variantId = "";
    audioId = "";
    if (!target) return;
    loading = true;
    const result = await onInspect(target);
    // A newer choice has replaced this one.
    if (mine !== request) return;
    loading = false;
    failure = result.error ?? null;
    inspection = result.inspection ?? null;
    const track = inspection?.audio.find((a) => a.default) ?? inspection?.audio[0];
    audioId = track ? String(track.id) : "";
  }

  // svelte-ignore state_referenced_locally
  void load(streams.find((s) => s.url === initialUrl));

  async function send(): Promise<void> {
    if (!stream || sending) return;
    sending = true;
    failure = await onSend(stream, {
      ...(variantId ? { variantId: Number(variantId) } : {}),
      ...(audioId ? { audioId: Number(audioId) } : {}),
    });
    sent = failure === null;
    sending = false;
  }

  function duration(ms: number): string {
    const s = Math.round(ms / 1000);
    const two = (n: number) => String(n).padStart(2, "0");
    return s >= 3600
      ? `${Math.floor(s / 3600)}:${two(Math.floor((s % 3600) / 60))}:${two(s % 60)}`
      : `${Math.floor(s / 60)}:${two(s % 60)}`;
  }
</script>

<section class="stack" aria-label="Save video">
  <div class="head">
    <h2>Save video</h2>
    <button type="button" class="btn ghost icon-only small" aria-label="Close" onclick={onClose}>
      <Icon name="close" size={16} />
    </button>
  </div>

  {#if streams.length === 0}
    <p class="hint">
      No video was found on this tab. Load the page again and play the video. “Button on videos” must be on.
    </p>
  {:else}
    <label class="field">
      <span>Video</span>
      <select
        value={url}
        disabled={sending}
        onchange={(e) => {
          url = e.currentTarget.value;
          void load(streams.find((s) => s.url === url));
        }}
      >
        {#each streams as s (s.id)}
          <option value={s.url}>{s.label} · {s.kind.toUpperCase()} · {s.host}</option>
        {/each}
      </select>
    </label>

    {#if loading}
      <p class="hint" role="status">Reading the qualities…</p>
    {:else if inspection && !inspection.supported}
      <p class="message err" role="status">
        <strong>{inspection.drm ? "DRM — Unsupported" : "Cannot be saved"}</strong>
        {#if inspection.reason}<span>{inspection.reason}</span>{/if}
      </p>
    {:else if inspection}
      <label class="field">
        <span>Quality</span>
        <select bind:value={variantId} disabled={sending}>
          <option value="">Best quality</option>
          {#each inspection.variants as v (v.id)}
            <option value={String(v.id)} disabled={!v.supported}>{variantLabel(v)}</option>
          {/each}
        </select>
      </label>
      <label class="field">
        <span>Audio</span>
        <select bind:value={audioId} disabled={sending || inspection.audio.length === 0}>
          {#each inspection.audio as a (a.id)}
            <option value={String(a.id)}>{audioLabel(a)}</option>
          {:else}
            <option value="">Included in the video</option>
          {/each}
        </select>
      </label>
      {#if inspection.durationMs !== undefined}
        <p class="hint">
          {duration(inspection.durationMs)}{inspection.estimatedBytes
            ? ` · about ${Math.max(1, Math.round(inspection.estimatedBytes / 1_000_000))} MB at best quality`
            : ""}
        </p>
      {/if}
      <button type="button" class="btn primary" disabled={sending || sent} onclick={() => void send()}>
        <Icon name={sent ? "check" : "download"} size={16} />
        {sending ? "Sending…" : sent ? "Sent to Downdeck" : "Download as MP4"}
      </button>
    {/if}
    {#if failure}
      <p class="message err" role="alert">{STREAM_FAILURE_TEXT[failure]}</p>
    {/if}
  {/if}
</section>

<style>
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .message {
    display: flex;
    flex-direction: column;
  }
</style>
