<script lang="ts">
  import { onMount } from "svelte";
  import { ask } from "../../src/lib/ask";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { describeConnection } from "../../src/lib/connection";
  import type { HostStatusSnapshot } from "../../src/lib/types";
  import { allowVideoButton } from "../../src/lib/videoAccess";

  let snap = $state.raw<HostStatusSnapshot | null>(null);
  let message = $state("");
  const connection = $derived(describeConnection(snap?.connection, snap?.daemonVersion));
  const videoReady = $derived(Boolean(snap?.permissionsGranted.allUrls && snap.settings.videoButton));

  /** Downdeck starts by itself when it is needed, so a stopped one is no problem. */
  const working = $derived(snap?.connection === "connected" || snap?.connection === "daemon_offline");

  async function refresh(): Promise<void> {
    try {
      snap = await ask<HostStatusSnapshot>({ type: "get_snapshot" });
    } catch {
      message = "The extension does not answer. Close this page and open it again.";
    }
  }

  async function checkAgain(): Promise<void> {
    message = "";
    await refresh();
    if (snap?.connection === "host_missing") message = "This browser is not connected yet.";
  }

  async function onVideos(): Promise<void> {
    message = (await allowVideoButton().catch(() => false)) ? "" : "Without the access, videos get no button.";
    await refresh();
  }

  onMount(() => {
    void refresh();
    // The person can start or connect the app while this page is open.
    const again = () => {
      if (document.visibilityState === "visible") void refresh();
    };
    document.addEventListener("visibilitychange", again);
    // With both windows side by side, this page stays visible all the time.
    window.addEventListener("focus", again);
    return () => {
      document.removeEventListener("visibilitychange", again);
      window.removeEventListener("focus", again);
    };
  });
</script>

<main class="stack">
  <header>
    <h1><BrandMark wordmark size={28} /></h1>
    <span class="badge {connection.tone}"><Icon name={connection.icon} size={16} />{connection.text}</span>
  </header>

  <section class="panel">
    {#if snap?.connection === "host_missing"}
      <h2>One step left: connect this browser</h2>
      <p>Until then, the browser loads your downloads itself, as before.</p>
      <ol>
        <li>Open the Downdeck app on this computer. If you do not have it yet, install it first.</li>
        <li>In the app, open <strong>Settings</strong>, then <strong>Browser &amp; Media</strong>.</li>
        <li>Click <strong>Connect…</strong> next to this browser, and come back to this page.</li>
      </ol>
      <button type="button" class="btn" onclick={() => void checkAgain()}>
        <Icon name="refresh" size={16} /> Check again
      </button>
    {:else}
      <h2>{working ? "Your downloads now go to Downdeck" : "Downdeck for your browser"}</h2>
      <p>
        Click a download link as usual. Downdeck takes the file over from the browser. When it cannot do that, the
        browser loads the file itself, so nothing gets lost.
      </p>
      {#if connection.help}<p class="message {connection.tone}">{connection.help}</p>{/if}
      <p class="hint">You can switch this off at any time: click the Downdeck icon in the toolbar.</p>
    {/if}
  </section>

  <section class="panel">
    <h2>Videos</h2>
    <p>
      Downdeck can show a download button when you point at a video. For that, the browser asks if Downdeck may read data
      on all sites. The extension only looks for videos, and sends nothing to the internet.
    </p>
    {#if videoReady}
      <p class="message ok"><Icon name="check-circle" size={16} /> The button on videos is on.</p>
    {:else}
      <button type="button" class="btn primary" disabled={!snap} onclick={() => void onVideos()}>
        Show a download button on videos
      </button>
    {/if}
    <p class="hint">Copy-protected videos and YouTube do not get the button.</p>
  </section>

  <p class="hint" role="status" aria-live="polite">{message}</p>
</main>

<style>
  main {
    max-width: 560px;
    margin: 0 auto;
    padding: var(--sp-5) var(--sp-4);
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  h1 {
    display: flex;
  }
  h2 {
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .panel {
    padding: var(--sp-4);
    background: var(--bg-surface);
  }
  ol {
    margin: 0;
    padding-left: var(--sp-5);
  }
  .panel > .btn {
    align-self: flex-end;
  }
  .message :global(.icon) {
    vertical-align: middle;
  }
</style>
