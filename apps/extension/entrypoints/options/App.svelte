<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import { ask } from "../../src/lib/ask";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { describeConnection } from "../../src/lib/connection";
  import {
    DEFAULT_ALARM_SECS,
    defaultSettings,
    MAX_ALARM_SECS,
    MAX_MIN_SIZE_BYTES,
    MIN_ALARM_SECS,
    normalizeHost,
    sanitizeSettings,
    SETTINGS_STORAGE_KEY,
  } from "../../src/lib/settings";
  import { joinSize, SIZE_UNITS, splitSize, type SizeUnit } from "../../src/lib/size";
  import type { ExtensionSettings, HostStatusSnapshot } from "../../src/lib/types";

  let settings = $state<ExtensionSettings>(defaultSettings());
  let includeExtText = $state<string>("");
  let excludeExtText = $state<string>("");
  let newBypassHost = $state<string>("");
  let newTrustedHost = $state<string>("");
  let newTrustedSub = $state<boolean>(false);
  let statusMsg = $state<string>("");
  let permWebReq = $state<boolean>(false);
  let permCookies = $state<boolean>(false);
  let host = $state.raw<Pick<HostStatusSnapshot, "connection" | "daemonVersion"> | null>(null);
  const connection = $derived(describeConnection(host?.connection, host?.daemonVersion));
  let shortcut = $state("Alt+Shift+V");
  let sizeValue = $state<number | null>(null);
  let sizeUnit = $state<SizeUnit>("MB");

  /** The stored bytes change only when the person changes the number or its unit. */
  function onSize(): void {
    settings.minSizeBytes = joinSize(sizeValue, sizeUnit) ?? settings.minSizeBytes;
  }

  async function refreshConnection(): Promise<void> {
    try {
      const res = (await browser.runtime.sendMessage({ type: "get_snapshot" })) as HostStatusSnapshot;
      if (res && typeof res === "object" && "connection" in res) host = res;
    } catch {
      host = null;
    }
  }

  /** The person may have changed the shortcut in the browser, or removed it. */
  async function loadShortcut(): Promise<void> {
    try {
      const command = (await browser.commands.getAll()).find((c) => c.name === "open-stream-picker");
      if (command) shortcut = command.shortcut ?? "";
    } catch {
      // The suggested one stays.
    }
  }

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
    ({ value: sizeValue, unit: sizeUnit } = splitSize(settings.minSizeBytes));
    await refreshPerms();
  }

  async function save(next: ExtensionSettings, note = "Settings saved."): Promise<void> {
    const clean = sanitizeSettings({
      ...next,
      includeExtensions: includeExtText.split(",").map((s) => s.trim()).filter(Boolean),
      excludeExtensions: excludeExtText.split(",").map((s) => s.trim()).filter(Boolean),
    });
    settings = clean;
    ({ value: sizeValue, unit: sizeUnit } = splitSize(clean.minSizeBytes));
    try {
      await ask({ type: "save_settings", settings: clean }).catch(async () => {
        await browser.storage.local.set({ [SETTINGS_STORAGE_KEY]: clean });
      });
      statusMsg = note;
    } catch {
      statusMsg = "The settings were not saved.";
    }
  }

  async function addBypass(): Promise<void> {
    const host = normalizeHost(newBypassHost);
    if (!host) {
      statusMsg = "Enter only the name of the site, for example files.example.com.";
      return;
    }
    if (!settings.bypassHosts.some((r) => r.host === host)) {
      await save({ ...settings, bypassHosts: [...settings.bypassHosts, { host, includeSubdomains: false }] }, `The browser downloads files from ${host}.`);
    }
    newBypassHost = "";
  }

  async function addTrusted(): Promise<void> {
    const host = normalizeHost(newTrustedHost);
    if (!host) {
      statusMsg = "Enter only the name of the site, for example files.example.com.";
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
      statusMsg = "Without the permission, the site was not added.";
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

  onMount(() => {
    void load();
    void refreshConnection();
    void loadShortcut();
  });
</script>

<main class="options">
  <header>
    <h1><BrandMark wordmark size={28} /><span class="sr-only"> settings</span></h1>
    <span class="badge {connection.tone}"><Icon name={connection.icon} size={16} />{connection.text}</span>
  </header>
  {#if connection.help}
    <p class="message {connection.tone}">
      {#if host?.connection === "host_missing"}<strong>Open Downdeck to finish setup.</strong>{/if}
      {connection.help}
    </p>
  {/if}

  <section class="panel">
    <h2>What to capture</h2>
    <div class="grid2">
      <div class="field">
        <label for="min-size">Smallest file</label>
        <div class="inline">
          <input
            id="min-size"
            type="number"
            min="0"
            max={MAX_MIN_SIZE_BYTES / SIZE_UNITS[sizeUnit]}
            step="any"
            bind:value={sizeValue}
            oninput={onSize}
          />
          <select class="unit" aria-label="Unit of the smallest file" bind:value={sizeUnit} onchange={onSize}>
            {#each Object.keys(SIZE_UNITS) as unit (unit)}<option>{unit}</option>{/each}
          </select>
        </div>
      </div>
      <div class="field">
        <label for="alarm-secs">Check the connection every (seconds, {MIN_ALARM_SECS}–{MAX_ALARM_SECS})</label>
        <input
          id="alarm-secs"
          type="number"
          min={MIN_ALARM_SECS}
          max={MAX_ALARM_SECS}
          value={settings.alarmPeriodSecs || DEFAULT_ALARM_SECS}
          oninput={(e) => (settings.alarmPeriodSecs = Number(e.currentTarget.value))}
        />
      </div>
    </div>
    <div class="field">
      <label for="inc-ext">Always capture these file types when the size is unknown</label>
      <input id="inc-ext" type="text" bind:value={includeExtText} />
    </div>
    <div class="field">
      <label for="exc-ext">Never capture these file types</label>
      <input id="exc-ext" type="text" bind:value={excludeExtText} />
    </div>
    <p class="hint">Separate file types with commas, for example: zip, iso.</p>
    <p class="hint">
      Permission to capture downloads: <strong>{permWebReq ? "granted" : "not granted"}</strong>. The switch in the popup
      asks for it.
    </p>
    <button class="btn primary" type="button" onclick={() => save(settings)}>Save</button>
  </section>

  <section class="panel">
    <h2>Keyboard shortcut</h2>
    <p>
      {#if shortcut}
        <kbd>{shortcut}</kbd> opens the quality choice for a video on the current tab.
      {:else}
        No shortcut is set for the quality choice of a video.
      {/if}
    </p>
    <p class="hint">You can change it where your browser lists its extensions, under keyboard shortcuts.</p>
  </section>

  <section class="panel">
    <h2>Sites to leave to the browser</h2>
    <form
      class="inline"
      onsubmit={(e) => {
        e.preventDefault();
        void addBypass();
      }}
    >
      <input type="text" placeholder="example.com" bind:value={newBypassHost} aria-label="Site to leave to the browser" />
      <button class="btn" type="submit"><Icon name="plus" size={16} /> Add</button>
    </form>
    {@render hosts(settings.bypassHosts, (host) =>
      save({ ...settings, bypassHosts: settings.bypassHosts.filter((r) => r.host !== host) }),
    )}
  </section>

  <section class="panel">
    <h2>Sites that need your login</h2>
    <p class="hint">
      Downdeck uses the login cookies of this browser for these sites. They are read only when a download starts, go only
      to Downdeck on this computer, and are not stored on disk. Permission:
      <strong>{permCookies ? "granted" : "not granted"}</strong>.
    </p>
    <form
      class="inline"
      onsubmit={(e) => {
        e.preventDefault();
        void addTrusted();
      }}
    >
      <input type="text" placeholder="files.example.com" bind:value={newTrustedHost} aria-label="Site that needs your login" />
      <label class="check"><input type="checkbox" bind:checked={newTrustedSub} /> Subdomains too</label>
      <button class="btn" type="submit"><Icon name="plus" size={16} /> Add</button>
    </form>
    {@render hosts(settings.trustedHosts, (host) =>
      save({ ...settings, trustedHosts: settings.trustedHosts.filter((r) => r.host !== host) }),
    )}
  </section>

  <p class="hint">No telemetry, no remote fonts, and no script that runs in the pages you visit.</p>
  <p class="status" role="status" aria-live="polite">{statusMsg}</p>
</main>

{#snippet hosts(rules: ExtensionSettings["bypassHosts"], remove: (host: string) => void)}
  {#if rules.length > 0}
    <ul>
      {#each rules as rule (rule.host)}
        <li>
          <Icon name="globe" size={16} />
          <span class="mono ellipsis">{rule.host}</span>
          {#if rule.includeSubdomains}<span class="hint">and subdomains</span>{/if}
          <button class="btn ghost danger small" type="button" aria-label={`Remove ${rule.host}`} onclick={() => remove(rule.host)}>
            <Icon name="trash" size={16} /> Remove
          </button>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<style>
  .options {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 680px;
    margin: 0 auto;
    padding: var(--sp-4);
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
  .inline .unit {
    flex: none;
    width: 72px;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    padding: var(--sp-1) 0;
    border-top: var(--hairline) solid var(--line-hairline);
  }
  li .btn {
    margin-left: auto;
  }
  .status {
    min-height: 18px;
    color: var(--status-info);
  }
</style>
