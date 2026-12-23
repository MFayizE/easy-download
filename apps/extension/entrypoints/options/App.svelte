<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import {
    DEFAULT_ALARM_SECS,
    defaultSettings,
    MAX_ALARM_SECS,
    MIN_ALARM_SECS,
    normalizeHost,
    sanitizeSettings,
    SETTINGS_STORAGE_KEY,
  } from "../../src/lib/settings";
  import type { ExtensionSettings } from "../../src/lib/types";

  let settings = $state<ExtensionSettings>(defaultSettings());
  let includeExtText = $state<string>("");
  let excludeExtText = $state<string>("");
  let newBypassHost = $state<string>("");
  let newTrustedHost = $state<string>("");
  let newTrustedSub = $state<boolean>(false);
  let newAuthHost = $state<string>("");
  let statusMsg = $state<string>("");
  let permWebReq = $state<boolean>(false);
  let permCookies = $state<boolean>(false);

  async function refreshPerms(): Promise<void> {
    try {
      const [wr, urls, ck] = await Promise.all([
        browser.permissions.contains({ permissions: ["webRequest"] }),
        browser.permissions.contains({ origins: ["<all_urls>"] }),
        browser.permissions.contains({ permissions: ["cookies"] }),
      ]);
      permWebReq = wr && urls;
      permCookies = ck;
    } catch {
      permWebReq = false;
      permCookies = false;
    }
  }

  async function load(): Promise<void> {
    try {
      const raw = await browser.storage.local.get(SETTINGS_STORAGE_KEY);
      settings = sanitizeSettings(raw[SETTINGS_STORAGE_KEY]);
    } catch {
      settings = defaultSettings();
    }
    includeExtText = settings.includeExtensions.join(", ");
    excludeExtText = settings.excludeExtensions.join(", ");
    await refreshPerms();
  }

  async function save(next: ExtensionSettings, note = "Settings saved."): Promise<void> {
    const clean = sanitizeSettings({
      ...next,
      includeExtensions: includeExtText.split(",").map((s) => s.trim()).filter(Boolean),
      excludeExtensions: excludeExtText.split(",").map((s) => s.trim()).filter(Boolean),
    });
    settings = clean;
    await browser.runtime.sendMessage({ type: "save_settings", settings: clean }).catch(async () => {
      await browser.storage.local.set({ [SETTINGS_STORAGE_KEY]: clean });
    });
    statusMsg = note;
  }

  async function addBypass(): Promise<void> {
    const host = normalizeHost(newBypassHost);
    if (!host) {
      statusMsg = "Enter a valid hostname (no scheme or path).";
      return;
    }
    if (!settings.bypassHosts.some((r) => r.host === host)) {
      await save({ ...settings, bypassHosts: [...settings.bypassHosts, { host, includeSubdomains: false }] }, `Added bypass for ${host}.`);
    }
    newBypassHost = "";
  }

  async function addTrusted(): Promise<void> {
    const host = normalizeHost(newTrustedHost);
    if (!host) {
      statusMsg = "Enter a valid hostname (no scheme or path).";
      return;
    }
    let ok: boolean;
    try {
      ok = await browser.permissions.request({
        permissions: ["cookies"],
        origins: [`*://${host}/*`],
      });
    } catch {
      ok = false;
    }
    await refreshPerms();
    if (!ok) {
      statusMsg = "Optional permission denied; host was not added.";
      return;
    }
    await save(
      {
        ...settings,
        trustedHosts: [
          ...settings.trustedHosts.filter((r) => r.host !== host),
          { host, includeSubdomains: newTrustedSub },
        ],
      },
      `Trusted ${host}.`,
    );
    newTrustedHost = "";
    newTrustedSub = false;
  }

  async function addAuthHost(): Promise<void> {
    const host = normalizeHost(newAuthHost);
    if (!host) {
      statusMsg = "Enter a valid hostname.";
      return;
    }
    if (!settings.authCaptureHosts.includes(host)) {
      await save({ ...settings, authCaptureHosts: [...settings.authCaptureHosts, host] }, `Added HTTP-auth host ${host}.`);
    }
    newAuthHost = "";
  }

  onMount(() => {
    void load();
  });
</script>

<main class="options">
  <header>
    <h1>Downdeck Options</h1>
    <p class="muted">
      All downloads run in your local daemon. No telemetry, remote fonts, or persistent content scripts.
    </p>
  </header>

  <section class="panel">
    <h2>Capture Threshold &amp; Filters</h2>
    <div class="field">
      <label for="min-size">Minimum file size (bytes, 0–10 GiB)</label>
      <input
        id="min-size"
        type="number"
        min="0"
        max={10 * 1024 * 1024 * 1024}
        bind:value={settings.minSizeBytes}
      />
    </div>
    <div class="field">
      <label for="inc-ext">Include extensions (unknown size, comma-separated)</label>
      <input id="inc-ext" type="text" bind:value={includeExtText} />
    </div>
    <div class="field">
      <label for="exc-ext">Exclude extensions (comma-separated)</label>
      <input id="exc-ext" type="text" bind:value={excludeExtText} />
    </div>
    <div class="field">
      <label for="alarm-secs">Status check interval (seconds, {MIN_ALARM_SECS}–{MAX_ALARM_SECS})</label>
      <input
        id="alarm-secs"
        type="number"
        min={MIN_ALARM_SECS}
        max={MAX_ALARM_SECS}
        value={settings.alarmPeriodSecs || DEFAULT_ALARM_SECS}
        oninput={(e) => (settings.alarmPeriodSecs = Number((e.currentTarget as HTMLInputElement).value))}
      />
    </div>
    <button class="btn btn-accent" onclick={() => save(settings)}>Save filters</button>
    <p class="muted">
      Auto-capture permission: <strong>{permWebReq ? "Granted" : "Not granted (manual mode)"}</strong>
    </p>
  </section>

  <section class="panel">
    <h2>Bypass Hosts</h2>
    <div class="inline">
      <input type="text" placeholder="example.com" bind:value={newBypassHost} aria-label="Bypass hostname" />
      <button class="btn" onclick={addBypass}>Add</button>
    </div>
    <ul class="list">
      {#each settings.bypassHosts as rule (rule.host)}
        <li class="row">
          <span>{rule.host}</span>
          <button
            class="btn btn-sm"
            onclick={() =>
              save({ ...settings, bypassHosts: settings.bypassHosts.filter((r) => r.host !== rule.host) })}
          >
            Remove
          </button>
        </li>
      {/each}
    </ul>
  </section>

  <section class="panel">
    <h2>Trusted Hosts (Login Session Handoff)</h2>
    <p class="muted">
      Only hostnames are stored here. Session data is read strictly at download time with your
      consent, sent only to your local daemon over OS-secured IPC, never stored on disk, and
      stripped automatically on cross-origin redirects. Permission status:
      <strong>{permCookies ? "Granted" : "Not granted"}</strong>.
    </p>
    <div class="inline">
      <input type="text" placeholder="files.example.com" bind:value={newTrustedHost} aria-label="Trusted hostname" />
      <label class="check"><input type="checkbox" bind:checked={newTrustedSub} /> Subdomains</label>
      <button class="btn btn-accent" onclick={addTrusted}>Add &amp; grant</button>
    </div>
    <ul class="list">
      {#each settings.trustedHosts as rule (rule.host)}
        <li class="row">
          <span>{rule.host}{rule.includeSubdomains ? " (+ subdomains)" : ""}</span>
          <button
            class="btn btn-sm"
            onclick={() =>
              save({ ...settings, trustedHosts: settings.trustedHosts.filter((r) => r.host !== rule.host) })}
          >
            Remove
          </button>
        </li>
      {/each}
    </ul>
  </section>

  <section class="panel">
    <h2>Power User: Opt-in HTTP Auth Hosts (Planned — not yet active)</h2>
    <p class="muted">
      Off by default and inactive in this release. When enabled in a future milestone, listed hosts
      will still require explicit confirmation per download.
    </p>
    <div class="inline">
      <input
        type="text"
        placeholder="intranet.example.com"
        bind:value={newAuthHost}
        aria-label="HTTP auth hostname"
        disabled
      />
      <button class="btn" disabled onclick={addAuthHost}>Add</button>
    </div>
    <ul class="list">
      {#each settings.authCaptureHosts as host (host)}
        <li class="row">
          <span>{host}</span>
          <button
            class="btn btn-sm"
            onclick={() =>
              save({ ...settings, authCaptureHosts: settings.authCaptureHosts.filter((h) => h !== host) })}
          >
            Remove
          </button>
        </li>
      {/each}
    </ul>
  </section>

  <p class="status" role="status" aria-live="polite">{statusMsg}</p>
</main>

<style>
  .options {
    max-width: 680px;
    margin: 0 auto;
    padding: var(--sp-4);
    background: var(--bg-app);
    color: var(--text-primary);
    font-family: var(--font-system);
    font-size: var(--fs-md);
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
  }
  h1 {
    margin: 0 0 var(--sp-1);
    font-size: var(--fs-xl);
    font-weight: var(--fw-semibold);
  }
  h2 {
    margin: 0 0 var(--sp-2);
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .muted {
    margin: var(--sp-1) 0;
    color: var(--text-secondary);
    font-size: var(--fs-sm);
  }
  .panel {
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
    padding: var(--sp-3);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    font-size: var(--fs-sm);
  }
  .inline,
  .row {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }
  .row {
    justify-content: space-between;
  }
  input[type="text"],
  input[type="number"] {
    padding: var(--sp-1) var(--sp-2);
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    font-family: var(--font-mono);
    font-size: var(--fs-sm);
    flex: 1;
  }
  .check {
    display: inline-flex;
    align-items: center;
    gap: var(--sp-1);
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
  .btn {
    align-self: flex-start;
    padding: var(--sp-1) var(--sp-3);
    background: var(--bg-surface);
    color: var(--text-primary);
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .btn-sm {
    padding: 2px var(--sp-2);
    font-size: var(--fs-xs);
  }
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
  input:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 2px;
  }
  .list {
    margin: 0;
    padding: 0;
    list-style: none;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }
  .status {
    min-height: 18px;
    margin: 0;
    font-size: var(--fs-sm);
    color: var(--status-info);
  }
</style>
