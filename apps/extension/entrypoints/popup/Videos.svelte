<script lang="ts">
  import { ask } from "../../src/lib/ask";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { STREAM_FAILURE_TEXT, type StreamFailure } from "../../src/lib/streamPicker";
  import {
    canSendStream,
    isSegmented,
    type DetectedStream,
    type StreamInspectionInfo,
  } from "../../src/lib/streamSniffer";
  import StreamPicker from "./StreamPicker.svelte";

  let {
    tabId,
    streams = $bindable(),
    picking = $bindable(),
    connected,
    say,
  }: {
    tabId: number;
    streams: DetectedStream[];
    /** The address the picker starts with; `null` while it is closed. */
    picking: string | null;
    connected: boolean;
    say: (message: string) => void;
  } = $props();

  let sending = $state("");
  const segmented = $derived(streams.filter(isSegmented));

  async function inspect(st: DetectedStream): Promise<{ inspection?: StreamInspectionInfo; error?: StreamFailure }> {
    try {
      const res = await ask<{ ok?: boolean; inspection?: StreamInspectionInfo; error?: StreamFailure }>({
        type: "inspect_stream",
        tabId,
        url: st.url,
      });
      if (!res?.ok || !res.inspection) return { error: res?.error ?? "failed" };
      // The list shows the same verdict.
      const { inspection } = res;
      streams = streams.map((s) => (s.url === st.url ? { ...s, inspection } : s));
      return { inspection };
    } catch {
      return { error: "failed" };
    }
  }

  async function send(
    st: DetectedStream,
    choice: { variantId?: number; audioId?: number } = {},
  ): Promise<StreamFailure | null> {
    if (tabId < 0 || !canSendStream(st)) return "refused";
    try {
      const res = await ask<{ ok?: boolean; error?: StreamFailure }>({
        type: "send_stream",
        tabId,
        url: st.url,
        ...choice,
      });
      if (!res?.ok) return res?.error ?? "failed";
      say(`Sent ${st.label} to Downdeck.`);
      return null;
    } catch {
      return "failed";
    }
  }

  async function sendBest(st: DetectedStream): Promise<void> {
    if (sending) return;
    sending = st.url;
    const failure = await send(st);
    if (failure) say(STREAM_FAILURE_TEXT[failure] ?? STREAM_FAILURE_TEXT.failed);
    sending = "";
  }
</script>

{#if picking !== null}
  {#key picking}
    <StreamPicker
      streams={segmented}
      initialUrl={picking}
      onInspect={inspect}
      onSend={send}
      onClose={() => (picking = null)}
    />
  {/key}
{:else if streams.length > 0}
  <section aria-labelledby="videos-title">
    <h2 id="videos-title">Videos on this page</h2>
    <ul>
      {#each streams as st (st.id)}
        <li class="stream-row">
          <div class="about">
            <span class="ellipsis" title={st.label}>{st.label}</span>
            {#if st.inspection && !st.inspection.supported}
              <span class="refused" title={st.inspection.reason ?? ""}>
                {st.inspection.drm ? "DRM — Unsupported" : "Cannot be saved"}
              </span>
            {:else}
              <span class="hint ellipsis">{st.kind.toUpperCase()} · {st.host}</span>
            {/if}
          </div>
          {#if isSegmented(st) && (!st.inspection || st.inspection.supported)}
            <button
              type="button"
              class="btn small ghost"
              disabled={sending !== "" || !connected}
              onclick={() => (picking = st.url)}
            >
              Choose…
            </button>
          {/if}
          {#if canSendStream(st)}
            <button
              type="button"
              class="btn small"
              disabled={sending !== "" || !connected}
              onclick={() => void sendBest(st)}
            >
              <Icon name="download" size={16} /> Download
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 42px;
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    margin-right: var(--sp-1);
    font-weight: var(--fw-medium);
    line-height: 16px;
  }
  .refused {
    color: var(--status-danger);
    font-size: var(--fs-xs);
  }
</style>
