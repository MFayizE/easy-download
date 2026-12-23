<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import { parseHttpUrl } from "../../src/lib/classify";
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
  import type { AttentionSummary, HostStatusSnapshot } from "../../src/lib/types";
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
  const autoReady = $derived(
    Boolean(
      snap &&
        snap.settings.captureEnabled &&
        snap.permissionsGranted.webRequest &&
        snap.permissionsGranted.allUrls &&
        snap.connection !== "update_required",
    ),
  );

  function announce(msg: string): void {
    liveMessage = msg;
  }

  async function refreshSnapshot(): Promise<void> {
    try {
      const res = (await browser.runtime.sendMessage({ type: "get_snapshot" })) as HostStatusSnapshot;
      if (res && typeof res === "object" && "connection" in res) {
        snap = res;
      }
    } catch {
      announce("Unable to contact extension background.");
    }
  }

  async function onToggleCapture(): Promise<void> {
    if (!snap || busy) return;
    const next = !snap.settings.captureEnabled;
    if (next && (!snap.permissionsGranted.webRequest || !snap.permissionsGranted.allUrls)) {
      let granted: boolean;
      try {
        granted = await browser.permissions.request({
          permissions: ["webRequest"],
          origins: ["<all_urls>"],
        });
      } catch {
        granted = false;
      }
      if (!granted) {
        announce("Optional permission denied. Manual mode remains active.");
        return;
      }
    }
    busy = true;
    try {
      await browser.runtime.sendMessage({ type: "toggle_capture", enabled: next });
      await refreshSnapshot();
      announce(next ? "Automatic capture enabled." : "Automatic capture paused.");
    } finally {
      busy = false;
    }
  }

  async function onToggleSiteBypass(): Promise<void> {
    if (!activeHost || busy) return;
    busy = true;
    try {
      await browser.runtime.sendMessage({ type: "toggle_site_bypass", host: activeHost });
      await refreshSnapshot();
      announce(siteBypassed ? `Resumed capture on ${activeHost}.` : `Bypassed ${activeHost}.`);
    } finally {
      busy = false;
    }
  }

  async function onBypassNext(): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await browser.runtime.sendMessage({ type: "arm_bypass_next" });
      await refreshSnapshot();
      announce("Next download bypassed for 10 seconds.");
    } finally {
      busy = false;
    }
  }

  async function onBulk(op: "pause_all" | "resume_all" | "start_daemon"): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      const res = (await browser.runtime.sendMessage({ type: op })) as HostStatusSnapshot;
      if (res && typeof res === "object" && "connection" in res) snap = res;
      announce(
        op === "start_daemon"
          ? "Daemon start requested."
          : op === "pause_all"
            ? "Paused active downloads."
            : "Resumed downloads.",
      );
    } catch {
      announce("Action failed.");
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
    await browser.runtime.sendMessage({ type: "trust_host", host, includeSubdomains: false });
    await refreshSnapshot();
    announce(`Trusted ${host} for future downloads.`);
  }

  async function onDismissTrust(): Promise<void> {
    await browser.runtime.sendMessage({ type: "dismiss_trust_prompt" });
    await refreshSnapshot();
  }

  function onOpenOptions(): void {
    void browser.runtime.openOptionsPage();
  }

  async function onCapturePage(): Promise<void> {
    if (busy || activeTabId < 0) return;
    busy = true;
    try {
      const res = (await browser.runtime.sendMessage({
        type: "capture_active_tab",
        tabId: activeTabId,
        mode: "page",
      })) as { ok?: boolean };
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
      const res = (await browser.runtime.sendMessage({
        type: "arm_refresh",
        id: item.id,
        filename: item.filename,
        host: item.host,
        ...(item.referrer ? { referrer: item.referrer } : {}),
        withCreds: refreshWithCreds,
      })) as { ok?: boolean; referrerError?: string };
      const recent = (await browser.runtime.sendMessage({
        type: "get_recent_browser_downloads",
      })) as Array<{ id: number; url: string; filename: string }>;
      if (Array.isArray(recent)) recentBrowserDls = recent;
      if (res?.referrerError) {
        refreshStatus = res.referrerError;
      } else {
        refreshStatus = `Refresh armed for ${item.filename} (5 min). Re-download it or pick below.`;
      }
      announce(refreshStatus);
    } catch {
      refreshStatus = "Could not arm link refresh.";
    } finally {
      busy = false;
    }
  }

  async function onPickRefreshDownload(downloadId: number): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      const res = (await browser.runtime.sendMessage({
        type: "pick_refresh_download",
        downloadId,
      })) as { outcome?: string; message?: string };
      refreshStatus = res?.message ?? "Refresh completed.";
      announce(refreshStatus);
      await refreshSnapshot();
    } catch {
      refreshStatus = "Refresh request failed — browser download kept.";
    } finally {
      busy = false;
    }
  }

  function connLabel(conn: HostStatusSnapshot["connection"]): { glyph: string; text: string; tone: string } {
    switch (conn) {
      case "connected":
        return {
          glyph: "●",
          text: snap?.daemonVersion ? `Connected v${snap.daemonVersion}` : "Connected",
          tone: "ok",
        };
      case "daemon_offline":
        return { glyph: "◐", text: "Daemon offline", tone: "warn" };
      case "update_required":
        return { glyph: "⚠", text: "Update required", tone: "danger" };
      default:
        return { glyph: "○", text: "Host not installed", tone: "danger" };
    }
  }

  async function loadTabStreams(tid: number): Promise<void> {
    if (tid < 0) return;
    try {
      const res = (await browser.runtime.sendMessage({
        type: "get_tab_streams",
        tabId: tid,
      })) as DetectedStream[];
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
      const res = (await browser.runtime.sendMessage({
        type: "inspect_stream",
        tabId: activeTabId,
        url: st.url,
      })) as { ok?: boolean; inspection?: StreamInspectionInfo; error?: StreamFailure };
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
      const res = (await browser.runtime.sendMessage({
        type: "send_stream",
        tabId: activeTabId,
        url: st.url,
        ...choice,
      })) as { ok?: boolean; error?: StreamFailure };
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
        if (picker.open) pickerUrl = segmented[0]?.url ?? "";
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
  <header class="row header">
    <h1 class="title"><BrandMark wordmark size={20} /></h1>
    {#if snap}
      {@const pill = connLabel(snap.connection)}
      <span class="pill pill-{pill.tone}">
        <span aria-hidden="true">{pill.glyph}</span>
        <span>{pill.text}</span>
      </span>
    {:else}
      <span class="pill pill-muted">Checking…</span>
    {/if}
  </header>

  {#if snap?.connection === "daemon_offline"}
    <section class="banner warn">
      <span>Local engine is stopped.</span>
      <button class="btn btn-sm" disabled={busy} onclick={() => onBulk("start_daemon")}>Start</button>
    </section>
  {:else if snap?.connection === "host_missing"}
    <section class="banner danger">
      <span>Run <code>downdeck native-host install</code> to connect.</span>
    </section>
  {:else if snap?.connection === "update_required"}
    <section class="banner danger">
      <span>Protocol mismatch. Update extension and app.</span>
    </section>
  {/if}

  {#if snap?.pendingTrustHost}
    <section class="banner info">
      <span>Auth failed on <strong>{snap.pendingTrustHost}</strong>.</span>
      <div class="btn-row">
        <button class="btn btn-sm btn-accent" disabled={busy} onclick={onTrustPending}>
          Trust {snap.pendingTrustHost}
        </button>
        <button class="btn btn-sm" onclick={onDismissTrust}>Dismiss</button>
      </div>
    </section>
  {/if}

  <section class="strip" aria-label="Live download summary">
    <span class="mono">↓ {formatSpeed(snap?.status.globalBps ?? 0)}</span>
    <span class="dot" aria-hidden="true">·</span>
    <span class="mono">{snap?.status.activeDownloads ?? 0} active</span>
    <span class="dot" aria-hidden="true">·</span>
    <span class="mono">{snap?.status.queued ?? 0} queued</span>
  </section>

  <section class="controls">
    <div class="row control-row">
      <label for="sw-capture">Capture downloads</label>
      <button
        id="sw-capture"
        type="button"
        role="switch"
        aria-checked={autoReady}
        class="switch"
        class:on={autoReady}
        disabled={busy || !snap || snap.connection === "update_required"}
        onclick={onToggleCapture}
      >
        {autoReady ? "ON" : "OFF"}
      </button>
    </div>

    {#if activeHost}
      <div class="row control-row">
        <label for="sw-site">Bypass {activeHost}</label>
        <button
          id="sw-site"
          type="button"
          role="switch"
          aria-checked={siteBypassed}
          class="switch"
          class:on={siteBypassed}
          disabled={busy || !snap}
          onclick={onToggleSiteBypass}
        >
          {siteBypassed ? "ON" : "OFF"}
        </button>
      </div>
    {/if}

    <div class="btn-row">
      <button
        class="btn flex1"
        disabled={busy || snap?.connection !== "connected"}
        onclick={() => onBulk("pause_all")}
      >
        Pause all
      </button>
      <button
        class="btn flex1"
        disabled={busy || snap?.connection !== "connected"}
        onclick={() => onBulk("resume_all")}
      >
        Resume all
      </button>
      <button
        class="btn flex1"
        class:btn-accent={bypassActive}
        disabled={busy || !snap}
        onclick={onBypassNext}
      >
        {bypassActive ? "Bypass armed" : "Bypass 10s"}
      </button>
    </div>
  </section>

  {#if snap && snap.status.awaitingRefresh > 0}
    <section class="card">
      <button
        type="button"
        class="row card-toggle"
        aria-expanded={showAttention}
        onclick={() => (showAttention = !showAttention)}
      >
        <span>Awaiting refresh</span>
        <span class="mono">{snap.status.awaitingRefresh}</span>
      </button>
      {#if showAttention}
        <label class="refresh-opt">
          <input type="checkbox" bind:checked={refreshWithCreds} />
          <span>Include login cookies</span>
        </label>
        <ul class="list">
          {#each snap.attention as item (item.id)}
            <li class="list-row attn-row">
              <div class="attn-meta">
                <span class="name">{item.filename}</span>
                <span class="muted">{item.host} · {formatAge(item.age_secs)}</span>
              </div>
              <button
                type="button"
                class="btn btn-sm"
                disabled={busy}
                onclick={() => onArmRefresh(item)}
              >
                Refresh
              </button>
            </li>
          {/each}
        </ul>
        {#if refreshStatus}
          <p class="note" role="status">{refreshStatus}</p>
        {/if}
        {#if recentBrowserDls.length > 0}
          <div class="picker">
            <div class="muted">Or match a recent browser download:</div>
            {#each recentBrowserDls as dl (dl.id)}
              <button
                type="button"
                class="picker-item"
                disabled={busy}
                onclick={() => onPickRefreshDownload(dl.id)}
              >
                {dl.filename || dl.url}
              </button>
            {/each}
          </div>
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
        <span>Streams on this tab</span>
        <span class="mono">{tabStreams.length}</span>
      </button>
      {#if showStreams}
        <ul class="list">
          {#each tabStreams as st (st.id)}
            <li class="list-row stream-row">
              <div class="attn-meta">
                <span class="name">{st.label}</span>
                <span class="muted">{st.kind.toUpperCase()} · {st.host}</span>
                {#if st.inspection && !st.inspection.supported}
                  <span class="drm-badge" title={st.inspection.reason ?? ""}>
                    {st.inspection.drm ? "DRM — Unsupported" : "Cannot be saved"}
                  </span>
                {/if}
              </div>
              <div class="stream-actions">
                {#if isSegmented(st)}
                  <button
                    type="button"
                    class="btn btn-sm"
                    disabled={Boolean(streamBusyUrl) || snap?.connection !== "connected"}
                    onclick={() => (pickerUrl = st.url)}
                  >
                    Choose…
                  </button>
                {/if}
                {#if canSendStream(st)}
                  <button
                    type="button"
                    class="btn btn-sm btn-accent"
                    disabled={Boolean(streamBusyUrl) || snap?.connection !== "connected"}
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
          <p class="note" role="status">{streamStatus}</p>
        {/if}
      {/if}
    </section>
  {/if}

  {#if snap && snap.recent.length > 0}
    <section class="card">
      <div class="card-head">Recent hand-offs</div>
      <ul class="list">
        {#each snap.recent as r (r.id)}
          <li class="list-row">
            <span class="name">{r.filename}</span>
            <span class="muted">{r.state}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if snap && snap.log[0]?.outcome === "fail_open"}
    <p class="note">
      Last fail-open: {snap.log[0].reason}{snap.log[0].duplicatePossible ? " (duplicate possible)" : ""}
    </p>
  {/if}

  <footer class="row footer">
    <button type="button" class="link-btn" onclick={onOpenOptions}>Options</button>
    <button
      type="button"
      class="link-btn"
      disabled={busy || activeTabId < 0}
      onclick={onCapturePage}
    >
      Capture links on this page…
    </button>
  </footer>

  <p class="sr-only" role="status" aria-live="polite">{liveMessage}</p>
</main>

<style>
  .stream-row {
    align-items: flex-start;
  }
  .stream-actions {
    display: flex;
    gap: var(--sp-1);
    flex-shrink: 0;
  }
  .drm-badge {
    display: inline-block;
    margin-top: 2px;
    font-size: var(--fs-xs);
    color: var(--status-danger);
    font-weight: var(--fw-semibold);
  }
  .popup {
    width: 340px;
    max-height: 480px;
    overflow-y: auto;
    padding: var(--sp-3);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-family: var(--font-system);
    font-size: var(--fs-md);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    box-sizing: border-box;
  }
  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
  }
  .title {
    margin: 0;
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .pill {
    font-size: var(--fs-xs);
    padding: 2px var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    white-space: nowrap;
  }
  .pill-ok {
    color: var(--status-success);
    border-color: var(--status-success);
  }
  .pill-warn {
    color: var(--status-warning);
    border-color: var(--status-warning);
  }
  .pill-danger {
    color: var(--status-danger);
    border-color: var(--status-danger);
  }
  .pill-muted {
    color: var(--text-secondary);
  }
  .banner {
    padding: var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    font-size: var(--fs-sm);
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }
  .banner.warn {
    border-color: var(--status-warning);
  }
  .banner.danger {
    border-color: var(--status-danger);
  }
  .banner.info {
    border-color: var(--status-info);
  }
  .strip {
    padding: var(--sp-2);
    background: var(--bg-subtle);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    font-size: var(--fs-sm);
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .mono {
    font-family: var(--font-mono);
    font-variant-numeric: tabular-nums;
  }
  .dot,
  .muted {
    color: var(--text-secondary);
    font-size: var(--fs-xs);
  }
  .controls {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .control-row label {
    font-size: var(--fs-sm);
  }
  .btn-row {
    display: flex;
    gap: var(--sp-1);
  }
  .flex1 {
    flex: 1;
  }
  .btn,
  .switch {
    font-family: var(--font-system);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    padding: var(--sp-1) var(--sp-2);
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .btn-sm {
    align-self: flex-start;
  }
  .btn:hover:not(:disabled),
  .switch:hover:not(:disabled) {
    background: var(--bg-hover);
  }
  .btn:disabled,
  .switch:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }
  .switch.on,
  .btn-accent {
    background: var(--accent);
    color: var(--on-accent);
    border-color: var(--accent);
  }
  .btn-accent:hover:not(:disabled) {
    background: var(--accent-hover);
    border-color: var(--accent-hover);
  }
  .btn:focus-visible,
  .switch:focus-visible,
  .link-btn:focus-visible,
  .card-toggle:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 2px;
  }
  .card {
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    padding: var(--sp-2);
    background: var(--bg-app);
  }
  .card-head {
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--text-secondary);
    margin-bottom: var(--sp-1);
  }
  .card-toggle {
    width: 100%;
    background: transparent;
    border: none;
    color: var(--status-warning);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    padding: 0;
    cursor: pointer;
  }
  .list {
    margin: var(--sp-1) 0 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .list-row {
    display: flex;
    justify-content: space-between;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
  }
  .name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .note {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-secondary);
  }
  .footer {
    border-top: var(--hairline) solid var(--line-hairline);
    padding-top: var(--sp-2);
  }
  .link-btn {
    background: transparent;
    border: none;
    padding: 0;
    color: var(--accent);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
    text-decoration: underline;
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
    white-space: nowrap;
  }
  .refresh-opt {
    display: flex;
    align-items: center;
    gap: 4px;
    font-size: var(--fs-xs);
    margin-top: var(--sp-1);
    color: var(--text-secondary);
  }
  .attn-row {
    align-items: center;
  }
  .attn-meta {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .picker {
    display: flex;
    flex-direction: column;
    gap: 3px;
    margin-top: var(--sp-1);
  }
  .picker-item {
    text-align: left;
    font-size: var(--fs-xs);
    padding: 3px 6px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
