<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { ask } from "../../src/lib/ask";
  import { parseHttpUrl } from "../../src/lib/classify";
  import { describeConnection } from "../../src/lib/connection";
  import { whyKept } from "../../src/lib/failure";
  import { formatAge, formatSpeed } from "../../src/lib/format";
  import { isOneShotBypassActive } from "../../src/lib/settings";
  import {
    OPEN_PICKER_KEY,
    OPEN_PICKER_MS,
    STREAM_FAILURE_TEXT,
    type StreamFailure,
  } from "../../src/lib/streamPicker";
  import {
    canSendStream,
    isSegmented,
    type DetectedStream,
    type StreamInspectionInfo,
  } from "../../src/lib/streamSniffer";
  import Switch from "../../src/lib/Switch.svelte";
  import type { AttentionSummary, HostStatusSnapshot } from "../../src/lib/types";
  import { allowVideoButton } from "../../src/lib/videoAccess";
  import StreamPicker from "./StreamPicker.svelte";

  let snap = $state<HostStatusSnapshot | null>(null);
  let activeHost = $state<string>("");
  let activeTabId = $state<number>(-1);
  let liveMessage = $state<string>("");
  let busy = $state<boolean>(false);
  let showAttention = $state<boolean>(false);
  let showStreams = $state<boolean>(true);
  let tabStreams = $state<DetectedStream[]>([]);
  let streamBusyUrl = $state<string>("");
  let streamStatus = $state<string>("");
  /** The stream the picker starts with; `null` while the picker is closed. */
  let pickerUrl = $state<string | null>(null);
  const segmented = $derived(tabStreams.filter(isSegmented));
  let refreshWithCreds = $state<boolean>(false);
  let refreshStatus = $state<string>("");
  let recentBrowserDls = $state<Array<{ id: number; url: string; filename: string }>>([]);

  const bypassActive = $derived(
    snap ? isOneShotBypassActive(snap.bypassNextUntil) : false,
  );
  const siteBypassed = $derived(
    Boolean(snap && activeHost && snap.settings.bypassHosts.some((r) => r.host === activeHost)),
  );
  const videoMutedHere = $derived(
    Boolean(snap && activeHost && (snap.settings.videoButtonMutedHosts ?? []).includes(activeHost)),
  );
  /** Without the app, or with one that does not fit, nothing is captured, whatever the setting says. */
  const usable = $derived(
    Boolean(snap && !["host_missing", "update_required"].includes(snap.connection)),
  );
  const capturing = $derived(Boolean(usable && snap?.settings.captureEnabled));
  const onVideos = $derived(
    Boolean(usable && snap?.settings.videoButton && snap.permissionsGranted.allUrls),
  );

  const connection = $derived(describeConnection(snap?.connection, snap?.daemonVersion));
  const connected = $derived(snap?.connection === "connected");
  const lastFailure = $derived(snap?.log[0]?.outcome === "fail_open" ? snap.log[0] : null);

  const NOT_DONE = "That did not work.";

  function announce(msg: string): void {
    liveMessage = msg;
  }

  async function refreshSnapshot(): Promise<void> {
    try {
      const res = await ask<HostStatusSnapshot>({ type: "get_snapshot" });
      if (res && typeof res === "object" && "connection" in res) {
        snap = res;
      }
    } catch {
      announce("The extension does not answer. Close this window and open it again.");
    }
  }

  async function onToggleCapture(): Promise<void> {
    if (!snap || busy) return;
    const next = !capturing;
    busy = true;
    try {
      await ask({ type: "toggle_capture", enabled: next });
      await refreshSnapshot();
      announce(next ? "Downloads are captured." : "Downloads are not captured.");
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onToggleVideos(): Promise<void> {
    if (!snap || busy) return;
    const next = !onVideos;
    busy = true;
    try {
      if (!next) {
        await ask({ type: "toggle_video_button", enabled: false });
        announce("Videos have no download button.");
      } else if (await allowVideoButton()) {
        announce("Videos have a download button.");
      } else {
        announce("Without the access to the sites, videos get no button.");
      }
      await refreshSnapshot();
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onUnmuteVideoHost(): Promise<void> {
    if (!activeHost || busy) return;
    busy = true;
    try {
      await ask({ type: "unmute_video_host", host: activeHost });
      await refreshSnapshot();
      announce(`Video button restored on ${activeHost}.`);
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onToggleSiteBypass(): Promise<void> {
    if (!activeHost || busy) return;
    busy = true;
    try {
      await ask({ type: "toggle_site_bypass", host: activeHost });
      await refreshSnapshot();
      announce(siteBypassed ? `The browser downloads files from ${activeHost}.` : `Downloads from ${activeHost} are captured.`);
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onBypassNext(): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await ask({ type: "arm_bypass_next" });
      await refreshSnapshot();
      announce("Capture is paused for 10 seconds.");
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onBulk(op: "pause_all" | "resume_all" | "start_daemon"): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      const res = await ask<HostStatusSnapshot>({ type: op });
      if (res && typeof res === "object" && "connection" in res) snap = res;
      announce(
        op === "start_daemon"
          ? "Downdeck starts."
          : op === "pause_all"
            ? "Paused active downloads."
            : "Resumed downloads.",
      );
    } catch {
      announce(NOT_DONE);
    } finally {
      busy = false;
    }
  }

  async function onTrustPending(): Promise<void> {
    const host = snap?.pendingTrustHost;
    if (!host || busy) return;
    let granted: boolean;
    try {
      granted = await browser.permissions.request({
        permissions: ["cookies"],
        origins: [`*://${host}/*`],
      });
    } catch {
      granted = false;
    }
    if (!granted) {
      announce("Permission declined; host was not trusted.");
      return;
    }
    try {
      await ask({ type: "trust_host", host, includeSubdomains: false });
      await refreshSnapshot();
      announce(`Trusted ${host} for future downloads.`);
    } catch {
      announce(NOT_DONE);
    }
  }

  async function onDismissTrust(): Promise<void> {
    try {
      await ask({ type: "dismiss_trust_prompt" });
      await refreshSnapshot();
    } catch {
      announce(NOT_DONE);
    }
  }

  function onOpenOptions(): void {
    void browser.runtime.openOptionsPage();
  }

  async function onCapturePage(): Promise<void> {
    if (busy || activeTabId < 0) return;
    busy = true;
    try {
      const res = await ask<{ ok?: boolean }>({
        type: "capture_active_tab",
        tabId: activeTabId,
        mode: "page",
      });
      announce(res?.ok ? "Opened LinkGrabber." : "Could not capture links on this page.");
    } catch {
      announce("Could not capture links on this page.");
    } finally {
      busy = false;
    }
  }

  async function onArmRefresh(item: AttentionSummary): Promise<void> {
    if (busy) return;
    busy = true;
    refreshStatus = "";
    try {
      const res = await ask<{ ok?: boolean; referrerError?: string }>({
        type: "arm_refresh",
        id: item.id,
        filename: item.filename,
        host: item.host,
        ...(item.referrer ? { referrer: item.referrer } : {}),
        withCreds: refreshWithCreds,
      });
      const recent = await ask<Array<{ id: number; url: string; filename: string }>>({
        type: "get_recent_browser_downloads",
      });
      if (Array.isArray(recent)) recentBrowserDls = recent;
      if (res?.referrerError) {
        refreshStatus = res.referrerError;
      } else {
        refreshStatus = `Start ${item.filename} again in the browser within 5 minutes, or choose it below.`;
      }
      announce(refreshStatus);
    } catch {
      refreshStatus = "Could not prepare the new link.";
    } finally {
      busy = false;
    }
  }

  async function onPickRefreshDownload(downloadId: number): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      const res = await ask<{ message?: string; browserCopyKept?: boolean }>({
        type: "pick_refresh_download",
        downloadId,
      });
      refreshStatus = res?.message ?? "The link is renewed.";
      if (res?.browserCopyKept) refreshStatus += " The browser keeps its download.";
      announce(refreshStatus);
      await refreshSnapshot();
    } catch {
      refreshStatus = "The link was not renewed. The browser keeps its download.";
    } finally {
      busy = false;
    }
  }

  async function loadTabStreams(tid: number): Promise<void> {
    if (tid < 0) return;
    try {
      const res = await ask<DetectedStream[]>({
        type: "get_tab_streams",
        tabId: tid,
      });
      if (Array.isArray(res)) tabStreams = res;
    } catch {
      tabStreams = [];
    }
  }

  function failureText(error: unknown): string {
    return STREAM_FAILURE_TEXT[error as StreamFailure] ?? STREAM_FAILURE_TEXT.failed;
  }

  async function inspectForPicker(
    st: DetectedStream,
  ): Promise<{ inspection?: StreamInspectionInfo; error?: StreamFailure }> {
    try {
      const res = await ask<{ ok?: boolean; inspection?: StreamInspectionInfo; error?: StreamFailure }>({
        type: "inspect_stream",
        tabId: activeTabId,
        url: st.url,
      });
      if (!res?.ok || !res.inspection) return { error: res?.error ?? "failed" };
      // The list below shows the same verdict.
      const { inspection } = res;
      tabStreams = tabStreams.map((s) => (s.url === st.url ? { ...s, inspection } : s));
      return { inspection };
    } catch {
      return { error: "failed" };
    }
  }

  async function sendStream(
    st: DetectedStream,
    choice: { variantId?: number; audioId?: number } = {},
  ): Promise<StreamFailure | null> {
    if (activeTabId < 0 || !canSendStream(st)) return "refused";
    try {
      const res = await ask<{ ok?: boolean; error?: StreamFailure }>({
        type: "send_stream",
        tabId: activeTabId,
        url: st.url,
        ...choice,
      });
      if (res?.ok) {
        announce(`Sent ${st.label} to Downdeck.`);
        return null;
      }
      return res?.error ?? "failed";
    } catch {
      return "failed";
    }
  }

  async function onSendStream(st: DetectedStream): Promise<void> {
    if (streamBusyUrl) return;
    streamBusyUrl = st.url;
    streamStatus = "";
    const failure = await sendStream(st);
    streamStatus = failure ? failureText(failure) : `Sent ${st.label} to Downdeck.`;
    streamBusyUrl = "";
  }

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

  onMount(() => {
    void refreshSnapshot();
    void (async () => {
      try {
        const picker = await pickerRequest();
        const tabs =
          picker.tabId === undefined
            ? await browser.tabs.query({ active: true, currentWindow: true })
            : [await browser.tabs.get(picker.tabId)];
        if (typeof tabs[0]?.id === "number") {
          activeTabId = tabs[0].id;
          await loadTabStreams(activeTabId);
        }
        // Plain files have no quality to choose. The list below offers them.
        if (picker.open && (segmented.length > 0 || tabStreams.length === 0)) pickerUrl = segmented[0]?.url ?? "";
        const parsed = tabs[0]?.url ? parseHttpUrl(tabs[0].url) : null;
        if (parsed) activeHost = parsed.hostname.toLowerCase();
      } catch {
        activeHost = "";
      }
    })();

    let port: ReturnType<typeof browser.runtime.connect> | null = null;
    try {
      port = browser.runtime.connect({ name: "popup" });
      port.onMessage.addListener((msg: unknown) => {
        if (!snap || !msg || typeof msg !== "object") return;
        const evt = msg as Record<string, unknown>;
        if (evt.type === "daemon_state" && typeof evt.connection === "string") {
          snap = { ...snap, connection: evt.connection as HostStatusSnapshot["connection"] };
        } else if (evt.type === "summary" && evt.status && typeof evt.status === "object") {
          snap = { ...snap, status: evt.status as HostStatusSnapshot["status"] };
        } else if (evt.type === "attention" && Array.isArray(evt.attention)) {
          snap = {
            ...snap,
            attention: evt.attention as HostStatusSnapshot["attention"],
            status: {
              ...snap.status,
              awaitingRefresh:
                typeof evt.awaitingRefresh === "number"
                  ? evt.awaitingRefresh
                  : evt.attention.length,
            },
          };
        }
      });
    } catch {
      port = null;
    }

    return () => {
      try {
        port?.disconnect();
      } catch {
        // Ignore port close races.
      }
    };
  });
</script>

<main class="popup">
  <header class="row">
    <h1 class="title"><BrandMark wordmark size={22} /></h1>
    <span class="badge {connection.tone}"><Icon name={connection.icon} size={16} />{connection.text}</span>
  </header>

  {#if snap?.connection === "host_missing"}
    <section class="notice err">
      <strong>Open Downdeck to finish setup</strong>
      <span>{connection.help}</span>
    </section>
  {:else if connection.help}
    <section class="notice {connection.tone}">
      <span>{connection.help}</span>
      {#if snap?.connection === "daemon_offline"}
        <button type="button" class="btn small" disabled={busy} onclick={() => onBulk("start_daemon")}>
          <Icon name="play" size={16} /> Start
        </button>
      {/if}
    </section>
  {/if}

  {#if snap?.pendingTrustHost}
    <section class="notice info">
      <span><strong>{snap.pendingTrustHost}</strong> asks for your login. Downdeck can use the one of this browser.</span>
      <div class="buttons">
        <button type="button" class="btn small primary ellipsis" disabled={busy} onclick={onTrustPending}>
          Trust {snap.pendingTrustHost}
        </button>
        <button type="button" class="btn small" onclick={onDismissTrust}>Dismiss</button>
      </div>
    </section>
  {/if}

  <section class="controls" aria-label="Capture">
    <Switch
      id="sw-capture"
      label="Capture downloads"
      checked={capturing}
      disabled={busy || !usable}
      onToggle={() => void onToggleCapture()}
    />
    <Switch
      id="sw-video"
      label="Button on videos"
      checked={onVideos}
      disabled={busy || !usable}
      onToggle={() => void onToggleVideos()}
    />
    {#if activeHost}
      <Switch
        id="sw-site"
        label={`Bypass ${activeHost}`}
        checked={siteBypassed}
        disabled={busy || !usable}
        onToggle={() => void onToggleSiteBypass()}
      />
      {#if videoMutedHere}
        <button type="button" class="btn small" disabled={busy} onclick={() => void onUnmuteVideoHost()}>
          Show video button on {activeHost}
        </button>
      {/if}
    {/if}
    <button type="button" class="btn" aria-pressed={bypassActive} disabled={busy || !usable} onclick={onBypassNext}>
      <Icon name="clock" size={16} />
      {bypassActive ? "Capture is paused" : "Pause capture 10s"}
    </button>
  </section>

  <section class="summary" aria-label="Live download summary">
    <span class="mono figures">
      <span class="speed"><Icon name="arrow-down" size={16} />{formatSpeed(snap?.status.globalBps ?? 0)}</span>
      <span>{snap?.status.activeDownloads ?? 0} active</span>
      <span>{snap?.status.queued ?? 0} queued</span>
    </span>
    <div class="buttons halves">
      <button type="button" class="btn" disabled={busy || !connected} onclick={() => onBulk("pause_all")}>
        <Icon name="pause" size={16} /> Pause all
      </button>
      <button type="button" class="btn" disabled={busy || !connected} onclick={() => onBulk("resume_all")}>
        <Icon name="play" size={16} /> Resume all
      </button>
    </div>
  </section>

  {#if snap && snap.status.awaitingRefresh > 0}
    <section class="card">
      <button
        type="button"
        class="row card-toggle warn"
        aria-expanded={showAttention}
        onclick={() => (showAttention = !showAttention)}
      >
        <Icon name="alert" size={16} />
        <span>Needs attention</span>
        <span class="num">{snap.status.awaitingRefresh}</span>
        <Icon name={showAttention ? "chevron-up" : "chevron-down"} size={16} />
      </button>
      {#if showAttention}
        <ul class="list">
          {#each snap.attention as item (item.id)}
            <li class="row">
              <div class="about">
                <span class="ellipsis" title={item.filename}>{item.filename}</span>
                <span class="hint ellipsis">Link expired · {item.host} · {formatAge(item.age_secs)} ago</span>
              </div>
              <button type="button" class="btn small" disabled={busy} onclick={() => onArmRefresh(item)}>
                <Icon name="refresh" size={16} /> Refresh link
              </button>
            </li>
          {/each}
        </ul>
        <label class="check">
          <input type="checkbox" bind:checked={refreshWithCreds} />
          <span>Include login cookies</span>
        </label>
        {#if refreshStatus}
          <p class="hint" role="status">{refreshStatus}</p>
        {/if}
        {#if recentBrowserDls.length > 0}
          <p class="hint">Downloads of the browser:</p>
          <ul class="list">
            {#each recentBrowserDls as dl (dl.id)}
              <li>
                <button type="button" class="btn small match" disabled={busy} onclick={() => onPickRefreshDownload(dl.id)}>
                  <span class="ellipsis">{dl.filename || dl.url}</span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      {/if}
    </section>
  {/if}

  {#if pickerUrl !== null}
    {#key pickerUrl}
      <StreamPicker
        streams={segmented}
        initialUrl={pickerUrl}
        onInspect={inspectForPicker}
        onSend={sendStream}
        onClose={() => (pickerUrl = null)}
      />
    {/key}
  {/if}

  {#if tabStreams.length > 0}
    <section class="card" aria-label="Streams on this tab">
      <button
        type="button"
        class="row card-toggle"
        aria-expanded={showStreams}
        onclick={() => (showStreams = !showStreams)}
      >
        <Icon name="video" size={16} />
        <span>Streams on this tab</span>
        <span class="num">{tabStreams.length}</span>
        <Icon name={showStreams ? "chevron-up" : "chevron-down"} size={16} />
      </button>
      {#if showStreams}
        <ul class="list">
          {#each tabStreams as st (st.id)}
            <li class="row stream-row">
              <div class="about">
                <span class="ellipsis" title={st.label}>{st.label}</span>
                <span class="hint ellipsis">{st.kind.toUpperCase()} · {st.host}</span>
                {#if st.inspection && !st.inspection.supported}
                  <span class="refused" title={st.inspection.reason ?? ""}>
                    {st.inspection.drm ? "DRM — Unsupported" : "Cannot be saved"}
                  </span>
                {/if}
              </div>
              <div class="buttons">
                {#if isSegmented(st)}
                  <button
                    type="button"
                    class="btn small"
                    disabled={Boolean(streamBusyUrl) || !connected}
                    onclick={() => (pickerUrl = st.url)}
                  >
                    Choose…
                  </button>
                {/if}
                {#if canSendStream(st)}
                  <button
                    type="button"
                    class="btn small primary"
                    disabled={Boolean(streamBusyUrl) || !connected}
                    onclick={() => void onSendStream(st)}
                  >
                    Send
                  </button>
                {/if}
              </div>
            </li>
          {/each}
        </ul>
        {#if streamStatus}
          <p class="hint" role="status">{streamStatus}</p>
        {/if}
      {/if}
    </section>
  {/if}

  {#if snap && snap.recent.length > 0}
    <section aria-labelledby="recent-title">
      <h2 id="recent-title">Sent to Downdeck</h2>
      <ul class="list">
        {#each snap.recent as r (r.id)}
          {@const expired = snap.attention.some((a) => a.id === r.id)}
          <li class="row recent" class:expired>
            <Icon name={expired ? "refresh" : "check"} size={16} />
            <span class="about ellipsis" title={r.filename}>{r.filename}</span>
            <span class="hint">{expired ? "Link expired" : `${formatAge((Date.now() - r.ts) / 1000)} ago`}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if lastFailure}
    <p class="hint failure">
      <Icon name="info" size={16} />
      <span>
        The browser kept the last download. {whyKept(lastFailure.reason)}
        {lastFailure.duplicatePossible ? "Downdeck may have it too." : ""}
      </span>
    </p>
  {/if}

  <footer class="row">
    <button
      type="button"
      class="btn ghost"
      title="Collect the links of this page"
      disabled={busy || activeTabId < 0}
      onclick={onCapturePage}
    >
      <Icon name="link" size={16} /> LinkGrabber
    </button>
    <button type="button" class="btn ghost" onclick={onOpenOptions}><Icon name="settings" size={16} /> Settings</button>
  </footer>

  <p class="hint live" role="status" aria-live="polite">{liveMessage}</p>
</main>

<style>
  /* Empty, it takes no room. It stays in the page, because screen readers watch it. */
  .live:empty {
    position: absolute;
  }
  .popup {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    width: 348px;
    max-height: 580px;
    padding: 14px;
    overflow: hidden auto;
    background: var(--bg-surface);
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .title {
    display: flex;
  }
  .notice {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 6px;
    padding: 10px 12px;
    border: var(--hairline) solid transparent;
    border-left: 3px solid var(--status-info);
    border-radius: var(--radius-sm);
    background: var(--status-info-bg);
    font-size: var(--fs-sm);
    overflow-wrap: anywhere;
  }
  .notice.warn {
    border-left-color: var(--status-warning);
    background: var(--status-warning-bg);
  }
  .notice.err {
    border-left-color: var(--status-danger);
    background: var(--status-danger-bg);
  }
  .notice.info {
    border-left-color: var(--status-info);
    background: var(--status-info-bg);
  }
  .controls,
  .summary {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .controls .btn {
    margin-top: var(--sp-1);
  }
  .summary {
    gap: var(--sp-2);
    padding-top: var(--sp-3);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .figures {
    display: flex;
    gap: var(--sp-3);
    font-size: var(--fs-sm);
    font-variant-numeric: tabular-nums;
    color: var(--text-secondary);
  }
  .speed {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    margin-right: auto;
    color: var(--text-primary);
    font-weight: var(--fw-semibold);
  }
  .buttons {
    display: flex;
    gap: var(--sp-2);
    min-width: 0;
    max-width: 100%;
  }
  .buttons .ellipsis {
    display: block;
    flex: 0 1 auto;
  }
  .halves > .btn {
    flex: 1;
  }
  .card {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: 10px 12px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    background: var(--bg-app);
  }
  .card-toggle {
    justify-content: flex-start;
    width: 100%;
    min-height: 24px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-primary);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    cursor: pointer;
  }
  .card-toggle.warn > :global(.icon:first-child) {
    color: var(--status-warning);
  }
  .card-toggle .num {
    margin-left: auto;
  }
  h2 {
    margin-bottom: var(--sp-1);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
  }
  .list {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
  }
  .recent {
    line-height: 20px;
  }
  .recent .about {
    display: block;
  }
  .recent > :global(.icon) {
    color: var(--status-success);
  }
  .recent.expired > :global(.icon) {
    color: var(--status-warning);
  }
  .refused {
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--status-danger);
  }
  .match {
    width: 100%;
    justify-content: flex-start;
  }
  .failure {
    display: flex;
    gap: var(--sp-1);
  }
  footer {
    margin: 0 calc(-1 * var(--sp-1));
    padding-top: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
</style>
