<script lang="ts">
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

<section class="picker" aria-label="Save stream">
  <div class="head">
    <strong>Save stream</strong>
    <button type="button" class="link" onclick={onClose}>Close</button>
  </div>

  {#if streams.length === 0}
    <p class="note">
      No stream detected on this tab. Play the video first; detection needs “Capture downloads”.
    </p>
  {:else}
    <label>
      <span>Stream</span>
      <select
        value={url}
        disabled={sending}
        onchange={(e) => {
          url = e.currentTarget.value;
          void load(streams.find((s) => s.url === url));
        }}
      >
        {#each streams as s (s.id)}
          <option value={s.url}>{s.kind.toUpperCase()} · {s.label} · {s.host}</option>
        {/each}
      </select>
    </label>

    {#if loading}
      <p class="note" role="status">Reading qualities…</p>
    {:else if inspection && !inspection.supported}
      <p class="refused" role="status">
        {inspection.drm ? "DRM — Unsupported" : "Cannot be saved"}
        {#if inspection.reason}<span class="note">{inspection.reason}</span>{/if}
      </p>
    {:else if inspection}
      <label>
        <span>Video</span>
        <select bind:value={variantId} disabled={sending}>
          <option value="">Best quality</option>
          {#each inspection.variants as v (v.id)}
            <option value={String(v.id)} disabled={!v.supported}>{variantLabel(v)}</option>
          {/each}
        </select>
      </label>
      <label>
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
        <p class="note">
          {duration(inspection.durationMs)}{inspection.estimatedBytes
            ? ` · about ${Math.max(1, Math.round(inspection.estimatedBytes / 1_000_000))} MB at best quality`
            : ""}
        </p>
      {/if}
      <button type="button" class="download" disabled={sending || sent} onclick={() => void send()}>
        {sending ? "Sending…" : sent ? "Sent to EASY DOWNLOAD" : "Download as MP4"}
      </button>
    {/if}
    {#if failure}
      <p class="refused" role="alert">{STREAM_FAILURE_TEXT[failure]}</p>
    {/if}
  {/if}
</section>

<style>
  .picker {
    border: var(--hairline) solid var(--accent);
    border-radius: var(--radius-sm);
    padding: var(--sp-2);
    background: var(--bg-app);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
  }
  .head {
    display: flex;
    justify-content: space-between;
  }
  label {
    display: grid;
    grid-template-columns: 52px minmax(0, 1fr);
    align-items: center;
    gap: var(--sp-1);
  }
  select {
    min-width: 0;
    font-size: var(--fs-xs);
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    padding: 3px var(--sp-1);
  }
  .note {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-secondary);
    font-weight: normal;
  }
  .refused {
    margin: 0;
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--status-danger);
    display: flex;
    flex-direction: column;
  }
  .download {
    padding: var(--sp-1) var(--sp-2);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--accent);
    color: var(--on-accent);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  .download:disabled {
    opacity: 0.6;
    cursor: default;
  }
  .link {
    background: transparent;
    border: none;
    padding: 0;
    color: var(--accent);
    font-size: var(--fs-xs);
    cursor: pointer;
    text-decoration: underline;
  }
  button:focus-visible,
  select:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 2px;
  }
</style>
