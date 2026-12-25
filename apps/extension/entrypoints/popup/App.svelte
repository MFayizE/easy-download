<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import { ask } from "../../src/lib/ask";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { parseHttpUrl } from "../../src/lib/classify";
  import { describeConnection } from "../../src/lib/connection";
  import { whyKept } from "../../src/lib/failure";
  import { formatAge, formatSpeed } from "../../src/lib/format";
  import { hostMatchesRules, isOneShotBypassActive, isVideoButtonMuted } from "../../src/lib/settings";
  import { OPEN_PICKER_KEY, OPEN_PICKER_MS } from "../../src/lib/streamPicker";
  import { isSegmented, type DetectedStream } from "../../src/lib/streamSniffer";
  import Switch from "../../src/lib/Switch.svelte";
  import type { HostStatusSnapshot } from "../../src/lib/types";
  import { allowVideoButton } from "../../src/lib/videoAccess";
  import ExpiredLinks from "./ExpiredLinks.svelte";
  import Videos from "./Videos.svelte";

  let snap = $state<HostStatusSnapshot | null>(null);
  let host = $state("");
  let tabId = $state(-1);
  let streams = $state<DetectedStream[]>([]);
  let picking = $state<string | null>(null);
  let message = $state("");
  let busy = $state(false);

  const connection = $derived(describeConnection(snap?.connection, snap?.daemonVersion));
  const connected = $derived(snap?.connection === "connected");
  /** Without the app, or with one that does not fit, nothing is captured, whatever the setting says. */
  const usable = $derived(
    Boolean(snap && !["host_missing", "update_required"].includes(snap.connection)),
  );
  const capturing = $derived(Boolean(usable && snap?.settings.captureEnabled));
  const bypassed = $derived(Boolean(snap && hostMatchesRules(host, snap.settings.bypassHosts)));
  const waiting = $derived(snap ? isOneShotBypassActive(snap.bypassNextUntil) : false);
  const onVideos = $derived(
    Boolean(usable && snap?.settings.videoButton && snap.permissionsGranted.allUrls),
  );
  const videosHiddenHere = $derived(
    Boolean(snap && host && onVideos && isVideoButtonMuted(snap.settings, host)),
  );
  const lastFailure = $derived(snap?.log[0]?.outcome === "fail_open" ? snap.log[0] : null);

  async function refresh(): Promise<void> {
    try {
      const res = await ask<HostStatusSnapshot>({ type: "get_snapshot" });
      if (res && typeof res === "object" && "connection" in res) snap = res;
    } catch {
      message = "The extension does not answer. Close this window and open it again.";
    }
  }

  /** Runs one command at a time, and shows the sentence that it returns. */
  async function act(run: () => Promise<string>, failed = "That did not work."): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      const done = await run();
      await refresh();
      message = done;
    } catch {
      message = failed;
    } finally {
      busy = false;
    }
  }

  const toggleCapture = () =>
    act(async () => {
      const enabled = !capturing;
      await ask({ type: "toggle_capture", enabled });
      return enabled ? "Downloads are captured." : "Downloads are not captured.";
    });

  const toggleVideos = () =>
    act(async () => {
      if (onVideos) {
        await ask({ type: "toggle_video_button", enabled: false });
        return "Videos have no download button.";
      }
      return (await allowVideoButton())
        ? "Videos have a download button."
        : "Without the access to the sites, videos get no button.";
    });

  const toggleSite = () =>
    act(async () => {
      const captured = bypassed;
      await ask({ type: "toggle_site_bypass", host });
      return captured ? `Downloads from ${host} are captured.` : `The browser downloads files from ${host}.`;
    });

  const showVideosHere = () =>
    act(async () => {
      await ask({ type: "unmute_video_host", host });
      return `Videos on ${host} have the button again.`;
    });

  const bypassNext = () =>
    act(async () => {
      await ask({ type: "arm_bypass_next" });
      return "Capture is paused for 10 seconds.";
    });

  const command = (type: "pause_all" | "resume_all" | "start_daemon", done: string) =>
    act(async () => {
      await ask({ type });
      return done;
    });

  const collectLinks = () =>
    act(async () => {
      const res = await ask<{ ok?: boolean }>({ type: "capture_active_tab", tabId, mode: "page" });
      if (!res?.ok) throw new Error("no links");
      return "The links are in a new tab.";
    }, "The links of this page cannot be read.");

  const trust = (site: string) =>
    act(async () => {
      const granted = await browser.permissions
        .request({ permissions: ["cookies"], origins: [`*://${site}/*`] })
        .catch(() => false);
      if (!granted) return "Without the permission, Downdeck cannot use your login.";
      await ask({ type: "trust_host", host: site, includeSubdomains: false });
      return `Downdeck uses your login for ${site}.`;
    });

  const dismissTrust = () =>
    act(async () => {
      await ask({ type: "dismiss_trust_prompt" });
      return "";
    });

  /** Whether this page was opened for the picker, and for which tab if not the active one. */
  async function pickerRequest(): Promise<{ open: boolean; tabId?: number }> {
    const fromHash = /^#picker=(\d+)$/.exec(location.hash);
    if (fromHash) return { open: true, tabId: Number(fromHash[1]) };
    try {
      const res = await browser.storage.session.get(OPEN_PICKER_KEY);
      const at = res[OPEN_PICKER_KEY];
      if (typeof at !== "number") return { open: false };
      await browser.storage.session.remove(OPEN_PICKER_KEY);
      return { open: Date.now() - at < OPEN_PICKER_MS };
    } catch {
      return { open: false };
    }
  }

  async function loadTab(): Promise<void> {
    const request = await pickerRequest();
    const tab =
      request.tabId === undefined
        ? (await browser.tabs.query({ active: true, currentWindow: true }))[0]
        : await browser.tabs.get(request.tabId);
    host = (tab?.url && parseHttpUrl(tab.url)?.hostname.toLowerCase()) || "";
    if (typeof tab?.id !== "number") return;
    tabId = tab.id;
    const found = await ask<DetectedStream[]>({ type: "get_tab_streams", tabId }).catch(() => []);
    if (Array.isArray(found)) streams = found;
    if (!request.open) return;
    // Plain files have no quality to choose, so the list offers them. Of several playlists, the one
    // that lists the qualities comes first.
    const playlists = streams.filter(isSegmented);
    const best = playlists.find((s) => s.inspection?.variants.length) ?? playlists[0];
    if (best || streams.length === 0) picking = best?.url ?? "";
  }

  /** The background page tells about changes while the popup is open. */
  function onEvent(event: unknown): void {
    if (!snap || !event || typeof event !== "object") return;
    const evt = event as Record<string, unknown>;
    if (evt.type === "daemon_state" && typeof evt.connection === "string") {
      snap = { ...snap, connection: evt.connection as HostStatusSnapshot["connection"] };
    } else if (evt.type === "summary" && evt.status && typeof evt.status === "object") {
      snap = { ...snap, status: evt.status as HostStatusSnapshot["status"] };
    } else if (evt.type === "attention" && Array.isArray(evt.attention)) {
      const awaitingRefresh =
        typeof evt.awaitingRefresh === "number" ? evt.awaitingRefresh : evt.attention.length;
      snap = {
        ...snap,
        attention: evt.attention as HostStatusSnapshot["attention"],
        status: { ...snap.status, awaitingRefresh },
      };
    }
  }

  onMount(() => {
    void refresh();
    // A page of the browser itself has no address and no videos.
    loadTab().catch(() => {});
    let port: ReturnType<typeof browser.runtime.connect> | null = null;
    try {
      port = browser.runtime.connect({ name: "popup" });
      port.onMessage.addListener(onEvent);
    } catch {
      // The figures then stay as they were when the popup opened.
    }
    return () => port?.disconnect();
  });
</script>

<main class="popup">
  <header>
    <h1 class="title"><BrandMark wordmark size={20} /></h1>
    <span class="badge {connection.tone}"><Icon name={connection.icon} size={16} />{connection.text}</span>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label="Settings"
      title="Settings"
      onclick={() => void browser.runtime.openOptionsPage()}
    >
      <Icon name="settings" size={16} />
    </button>
  </header>

  <div class="body">
    {#if connection.help}
      <section class="message {connection.tone}">
        {#if snap?.connection === "host_missing"}<strong>Open Downdeck to finish setup</strong>{/if}
        <span>{connection.help}</span>
        {#if snap?.connection === "daemon_offline"}
          <button
            type="button"
            class="btn small"
            disabled={busy}
            onclick={() => void command("start_daemon", "Downdeck starts.")}
          >
            <Icon name="play" size={16} /> Start
          </button>
        {/if}
      </section>
    {/if}

    {#if snap?.pendingTrustHost}
      {@const site = snap.pendingTrustHost}
      <section class="message">
        <span><strong>{site}</strong> asks for your login. Downdeck can use the one of this browser.</span>
        <div class="buttons">
          <button type="button" class="btn small primary" disabled={busy} onclick={() => void trust(site)}>
            <span class="ellipsis">Trust {site}</span>
          </button>
          <button type="button" class="btn small ghost" disabled={busy} onclick={() => void dismissTrust()}>
            Dismiss
          </button>
        </div>
      </section>
    {/if}

    {#if snap && snap.status.awaitingRefresh > 0}
      <ExpiredLinks items={snap.attention} count={snap.status.awaitingRefresh} {busy} {act} />
    {/if}

    <Videos {tabId} bind:streams bind:picking {connected} say={(text) => (message = text)} />

    <section aria-label="Capture">
      <Switch
        id="sw-capture"
        label="Capture downloads"
        checked={capturing}
        disabled={busy || !usable}
        onToggle={() => void toggleCapture()}
      />
      {#if host}
        <Switch
          id="sw-site"
          label={`Capture from ${host}`}
          checked={capturing && !bypassed}
          disabled={busy || !capturing}
          onToggle={() => void toggleSite()}
        />
      {/if}
      <Switch
        id="sw-video"
        label="Button on videos"
        checked={onVideos}
        disabled={busy || !usable}
        onToggle={() => void toggleVideos()}
      />
      {#if videosHiddenHere}
        <button type="button" class="btn small" disabled={busy} onclick={() => void showVideosHere()}>
          <span class="ellipsis">Show the button on {host} again</span>
        </button>
      {/if}
    </section>

    <section class="tools">
      <button type="button" disabled={busy || tabId < 0} onclick={() => void collectLinks()}>
        <Icon name="link" size={16} /> Collect the links of this page
      </button>
      <button type="button" aria-pressed={waiting} disabled={busy || !capturing} onclick={() => void bypassNext()}>
        <Icon name="clock" size={16} />
        {waiting ? "Capture is paused" : "Pause capture for 10 seconds"}
      </button>
    </section>

    {#if snap && snap.recent.length > 0}
      <section aria-labelledby="recent-title">
        <h2 id="recent-title">Sent to Downdeck</h2>
        <ul>
          {#each snap.recent as r (r.id)}
            {@const expired = snap.attention.some((a) => a.id === r.id)}
            <li class:expired>
              <Icon name={expired ? "refresh" : "check"} size={16} />
              <span class="ellipsis" title={r.filename}>{r.filename}</span>
              <span class="hint">{expired ? "Link expired" : `${formatAge((Date.now() - r.ts) / 1000)} ago`}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if lastFailure}
      <p class="hint">
        The browser kept the last download. {whyKept(lastFailure.reason)}
        {lastFailure.duplicatePossible ? "Downdeck may have it too." : ""}
      </p>
    {/if}
  </div>

  <p class="live" role="status" aria-live="polite">{message}</p>

  <footer class="deck">
    <div class="reading">
      <strong>{formatSpeed((connected && snap?.status.globalBps) || 0)}</strong>
      <span>
        {#if connected}
          {snap?.status.activeDownloads ?? 0} active, {snap?.status.queued ?? 0} queued
        {:else}
          Not connected
        {/if}
      </span>
    </div>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label="Resume all"
      title="Resume all"
      disabled={busy || !connected}
      onclick={() => void command("resume_all", "Resumed downloads.")}
    >
      <Icon name="play" size={16} />
    </button>
    <button
      type="button"
      class="btn ghost icon-only"
      aria-label="Pause all"
      title="Pause all"
      disabled={busy || !connected}
      onclick={() => void command("pause_all", "Paused active downloads.")}
    >
      <Icon name="pause" size={16} />
    </button>
  </footer>
</main>

<style>
  .popup {
    display: flex;
    flex-direction: column;
    width: 348px;
    max-height: 580px;
  }
  header {
    display: flex;
    flex: none;
    align-items: center;
    gap: var(--sp-1);
    height: 48px;
    padding: 0 var(--sp-2) 0 var(--sp-4);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .title {
    margin-right: auto;
  }
  .body {
    display: flex;
    flex: 1;
    flex-direction: column;
    gap: var(--sp-3);
    min-height: 0;
    padding: var(--sp-3) var(--sp-4);
    overflow: hidden auto;
  }
  .message {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
  }
  .message .btn:not(.primary) {
    color: var(--text-primary);
  }
  .buttons {
    display: flex;
    gap: var(--sp-1);
    max-width: 100%;
  }
  .btn:has(.ellipsis) {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
  }
  .tools {
    margin: 0 calc(-1 * var(--sp-2));
    padding-top: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .tools button {
    display: flex;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-height: 32px;
    padding: 0 var(--sp-2);
    border: 0;
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .tools button:hover:not(:disabled),
  .tools button[aria-pressed="true"] {
    background: var(--bg-subtle);
    color: var(--text-primary);
  }
  .tools button:disabled {
    opacity: 0.45;
    cursor: default;
  }
  .tools button:focus-visible {
    outline-offset: -2px;
  }
  .tools :global(.icon) {
    color: var(--text-muted);
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 28px;
    font-size: var(--fs-sm);
  }
  li .ellipsis {
    flex: 1;
  }
  li > :global(.icon) {
    color: var(--status-success);
  }
  .expired > :global(.icon) {
    color: var(--status-warning);
  }
  .live {
    flex: none;
    padding: var(--sp-2) var(--sp-4);
    background: var(--bg-selected);
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  /* Empty, it takes no room. It stays in the page, because screen readers watch it. */
  .live:empty {
    padding: 0;
  }
</style>
