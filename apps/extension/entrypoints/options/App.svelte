<script lang="ts">
  import { onMount } from "svelte";
  import { browser } from "wxt/browser";
  import { ask } from "../../src/lib/ask";
  import BrandMark from "../../src/lib/brand/BrandMark.svelte";
  import Icon from "../../src/lib/brand/Icon.svelte";
  import { describeConnection } from "../../src/lib/connection";
  import {
    defaultSettings,
    MAX_ALARM_SECS,
    MAX_MIN_SIZE_BYTES,
    MIN_ALARM_SECS,
    normalizeHost,
    sanitizeSettings,
    SETTINGS_STORAGE_KEY,
  } from "../../src/lib/settings";
  import { joinSize, SIZE_UNITS, splitSize, type SizeUnit } from "../../src/lib/size";
  import Switch from "../../src/lib/Switch.svelte";
  import type { ExtensionSettings, HostStatusSnapshot } from "../../src/lib/types";
  import { allowVideoButton } from "../../src/lib/videoAccess";

  const SITE_NEEDED = "Enter only the name of the site, for example files.example.com.";

  /** The stored settings. The popup, a button on a video and another tab can change them too. */
  let settings = $state.raw<ExtensionSettings>(defaultSettings());
  let host = $state.raw<Pick<HostStatusSnapshot, "connection" | "daemonVersion"> | null>(null);
  let allSites = $state(false);
  let cookies = $state(false);
  let shortcut = $state("Alt+Shift+V");
  let message = $state("");

  /** What the person typed in the form and did not save yet. */
  let edited = $state(false);
  let sizeValue = $state<number | null>(null);
  let sizeUnit = $state<SizeUnit>("MB");
  let sizeTouched = $state(false);
  let always = $state("");
  let never = $state("");
  let interval = $state<number | null>(null);

  let leaveSite = $state("");
  let loginSite = $state("");
  let loginSubdomains = $state(false);

  const connection = $derived(describeConnection(host?.connection, host?.daemonVersion));
  const onVideos = $derived(settings.videoButton && allSites);

  function show(next: ExtensionSettings): void {
    settings = next;
    if (edited) return;
    ({ value: sizeValue, unit: sizeUnit } = splitSize(next.minSizeBytes));
    sizeTouched = false;
    always = next.includeExtensions.join(", ");
    never = next.excludeExtensions.join(", ");
    interval = next.alarmPeriodSecs;
  }

  async function loadPermissions(): Promise<void> {
    [allSites, cookies] = await Promise.all([
      browser.permissions.contains({ origins: ["<all_urls>"] }).catch(() => false),
      browser.permissions.contains({ permissions: ["cookies"] }).catch(() => false),
    ]);
  }

  /** What can change outside of this page: the app, the permissions and the shortcut. */
  async function loadSurroundings(): Promise<void> {
    host = await ask<HostStatusSnapshot>({ type: "get_snapshot" }).catch(() => null);
    await loadPermissions();
    try {
      const command = (await browser.commands.getAll()).find((c) => c.name === "open-stream-picker");
      if (command) shortcut = command.shortcut ?? "";
    } catch {
      // The suggested one stays.
    }
  }

  async function save(next: ExtensionSettings, done: string): Promise<boolean> {
    const clean = sanitizeSettings(next);
    try {
      await ask({ type: "save_settings", settings: clean });
    } catch {
      message = "The settings were not saved.";
      return false;
    }
    show(clean);
    message = done;
    return true;
  }

  async function saveForm(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const list = (text: string) => text.split(",").map((s) => s.trim()).filter(Boolean);
    const size = sizeTouched ? joinSize(sizeValue, sizeUnit) : null;
    edited = false;
    const saved = await save(
      {
        ...settings,
        minSizeBytes: size ?? settings.minSizeBytes,
        alarmPeriodSecs: interval ?? settings.alarmPeriodSecs,
        includeExtensions: list(always),
        excludeExtensions: list(never),
      },
      "Settings saved.",
    );
    if (!saved) edited = true;
  }

  async function run(change: () => Promise<string>): Promise<void> {
    try {
      message = await change();
    } catch {
      message = "That did not work.";
    }
  }

  const toggleCapture = () =>
    run(async () => {
      const enabled = !settings.captureEnabled;
      await ask({ type: "toggle_capture", enabled });
      settings = { ...settings, captureEnabled: enabled };
      return enabled ? "Downloads are captured." : "Downloads are not captured.";
    });

  const toggleVideos = () =>
    run(async () => {
      const enabled = !onVideos;
      const allowed = enabled ? await allowVideoButton() : true;
      if (!enabled) await ask({ type: "toggle_video_button", enabled });
      settings = { ...settings, videoButton: enabled };
      await loadPermissions();
      if (!allowed) return "Without the access to the sites, videos get no button.";
      return enabled ? "Videos have a download button." : "Videos have no download button.";
    });

  const showButtonOn = (site: string) =>
    run(async () => {
      await ask({ type: "unmute_video_host", host: site });
      settings = {
        ...settings,
        videoButtonMutedHosts: settings.videoButtonMutedHosts.filter((h) => h !== site),
      };
      return `Videos on ${site} have the button again.`;
    });

  async function addLeaveSite(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const site = normalizeHost(leaveSite);
    if (!site) {
      message = SITE_NEEDED;
      return;
    }
    const others = settings.bypassHosts.filter((r) => r.host !== site);
    const bypassHosts = [...others, { host: site, includeSubdomains: false }];
    if (await save({ ...settings, bypassHosts }, `The browser downloads files from ${site}.`)) leaveSite = "";
  }

  async function addLoginSite(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    const site = normalizeHost(loginSite);
    if (!site) {
      message = SITE_NEEDED;
      return;
    }
    const granted = await browser.permissions
      .request({ permissions: ["cookies"], origins: [`*://${site}/*`] })
      .catch(() => false);
    await loadPermissions();
    if (!granted) {
      message = "Without the permission, the site was not added.";
      return;
    }
    const others = settings.trustedHosts.filter((r) => r.host !== site);
    const trustedHosts = [...others, { host: site, includeSubdomains: loginSubdomains }];
    if (await save({ ...settings, trustedHosts }, `Downdeck uses your login for ${site}.`)) {
      loginSite = "";
      loginSubdomains = false;
    }
  }

  onMount(() => {
    void browser.storage.local
      .get(SETTINGS_STORAGE_KEY)
      .then((raw) => show(sanitizeSettings(raw[SETTINGS_STORAGE_KEY])))
      .catch(() => show(defaultSettings()));
    void loadSurroundings();
    const onChanged = (changes: Record<string, { newValue?: unknown }>, area: string) => {
      const change = changes[SETTINGS_STORAGE_KEY];
      if (area === "local" && change) show(sanitizeSettings(change.newValue));
    };
    const onFocus = () => void loadSurroundings();
    browser.storage.onChanged.addListener(onChanged);
    window.addEventListener("focus", onFocus);
    return () => {
      browser.storage.onChanged.removeListener(onChanged);
      window.removeEventListener("focus", onFocus);
    };
  });
</script>

<main>
  <header class="pagehead">
    <h1><BrandMark wordmark size={24} /><span class="sr-only"> settings</span></h1>
    <span class="badge {connection.tone}"><Icon name={connection.icon} size={16} />{connection.text}</span>
  </header>
  {#if connection.help}
    <p class="message {connection.tone}">
      {#if host?.connection === "host_missing"}<strong>Open Downdeck to finish setup.</strong>{/if}
      {connection.help}
    </p>
  {/if}

  <section>
    <div class="about">
      <h2>Downloads</h2>
      <p class="hint">Which downloads go to Downdeck, and which stay in the browser.</p>
    </div>
    <div class="stack">
      <Switch
        id="capture"
        label="Capture downloads"
        checked={settings.captureEnabled}
        onToggle={() => void toggleCapture()}
      />
      <p class="hint">
        Hold <kbd>Alt</kbd> (Option on a Mac) while you click, and the browser loads this one file itself.
      </p>
      <form class="stack" onsubmit={(e) => void saveForm(e)} oninput={() => (edited = true)}>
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
                required
                bind:value={sizeValue}
                oninput={() => (sizeTouched = true)}
              />
              <select
                class="unit"
                aria-label="Unit of the smallest file"
                bind:value={sizeUnit}
                onchange={() => (sizeTouched = edited = true)}
              >
                {#each Object.keys(SIZE_UNITS) as unit (unit)}<option>{unit}</option>{/each}
              </select>
            </div>
          </div>
          <label class="field">
            <span>Check the connection every … seconds</span>
            <input type="number" min={MIN_ALARM_SECS} max={MAX_ALARM_SECS} required bind:value={interval} />
          </label>
        </div>
        <label class="field">
          <span>Always capture these file types when the size is unknown</span>
          <input type="text" bind:value={always} spellcheck="false" />
        </label>
        <label class="field">
          <span>Never capture these file types</span>
          <input type="text" bind:value={never} spellcheck="false" />
        </label>
        <div class="actions">
          <p class="hint">Separate file types with commas, for example: zip, iso.</p>
          <button class="btn primary" type="submit">Save</button>
        </div>
      </form>
    </div>
  </section>

  <section>
    <div class="about">
      <h2>Videos</h2>
      <p class="hint">The button needs access to all sites. If you took it away, the browser asks you again.</p>
    </div>
    <div class="stack">
      <Switch id="videos" label="Button on videos" checked={onVideos} onToggle={() => void toggleVideos()} />
      <p>
        {#if shortcut}
          <kbd>{shortcut}</kbd> opens the quality choice for a video on the current tab.
        {:else}
          No shortcut is set for the quality choice of a video.
        {/if}
      </p>
      <p class="hint">You can change it where your browser lists its extensions, under keyboard shortcuts.</p>
      {#if settings.videoButtonMutedHosts.length > 0}
        <h3>Sites without the button</h3>
        {@render sites(
          settings.videoButtonMutedHosts.map((h) => ({ host: h, includeSubdomains: false })),
          "Show again",
          (site) => void showButtonOn(site),
        )}
      {/if}
    </div>
  </section>

  <section>
    <div class="about">
      <h2>Sites to leave to the browser</h2>
      <p class="hint">Downdeck does not take over downloads from these sites.</p>
    </div>
    <div class="stack">
      <form class="inline" onsubmit={(e) => void addLeaveSite(e)}>
        <input
          type="text"
          placeholder="example.com"
          bind:value={leaveSite}
          aria-label="Site to leave to the browser"
          spellcheck="false"
        />
        <button class="btn" type="submit"><Icon name="plus" size={16} /> Add</button>
      </form>
      {@render sites(settings.bypassHosts, "Remove", (site) => {
        const bypassHosts = settings.bypassHosts.filter((r) => r.host !== site);
        void save({ ...settings, bypassHosts }, `Downloads from ${site} are captured.`);
      })}
    </div>
  </section>

  <section>
    <div class="about">
      <h2>Sites that need your login</h2>
      <p class="hint">
        Downdeck uses the login cookies of this browser for these sites. They are read only when a download starts, go
        only to Downdeck on this computer, and are not stored on disk. Permission: {cookies ? "granted" : "not granted"}.
      </p>
    </div>
    <div class="stack">
      <form class="inline" onsubmit={(e) => void addLoginSite(e)}>
        <input
          type="text"
          placeholder="files.example.com"
          bind:value={loginSite}
          aria-label="Site that needs your login"
          spellcheck="false"
        />
        <label class="check"><input type="checkbox" bind:checked={loginSubdomains} /> Subdomains too</label>
        <button class="btn" type="submit"><Icon name="plus" size={16} /> Add</button>
      </form>
      {@render sites(settings.trustedHosts, "Remove", (site) => {
        const trustedHosts = settings.trustedHosts.filter((r) => r.host !== site);
        void save({ ...settings, trustedHosts }, `Downdeck no longer uses your login for ${site}.`);
      })}
    </div>
  </section>

  <p class="hint foot">
    No telemetry and no remote fonts. A script runs in the pages you visit only while the button on videos is on.
  </p>
  <p class="toast" role="status" aria-live="polite">{message}</p>
</main>

{#snippet sites(rules: ExtensionSettings["bypassHosts"], action: string, run: (site: string) => void)}
  {#if rules.length > 0}
    <ul>
      {#each rules as rule (`${rule.host} ${rule.includeSubdomains}`)}
        <li>
          <span class="ellipsis">{rule.host}</span>
          {#if rule.includeSubdomains}<span class="hint">and subdomains</span>{/if}
          <button
            class="btn ghost small"
            type="button"
            aria-label={`${action} ${rule.host}`}
            onclick={() => run(rule.host)}
          >
            {action}
          </button>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<style>
  main {
    max-width: 860px;
    margin: 0 auto;
    padding: 0 var(--sp-5) var(--sp-6);
  }
  main > .message {
    margin-top: var(--sp-4);
  }
  section {
    display: grid;
    grid-template-columns: 240px minmax(0, 1fr);
    gap: var(--sp-3) var(--sp-6);
    padding: var(--sp-5) 0;
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  .about .hint {
    margin-top: var(--sp-1);
  }
  h3 {
    margin: var(--sp-2) 0 calc(-1 * var(--sp-2));
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  .inline .unit {
    flex: none;
    width: 78px;
  }
  .actions .hint {
    margin-right: auto;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 36px;
    font-size: var(--fs-sm);
    font-weight: var(--fw-medium);
  }
  li + li {
    border-top: var(--hairline) solid var(--line-hairline);
  }
  li .btn {
    margin-left: auto;
  }
  .foot {
    padding-top: var(--sp-4);
  }
  @media (max-width: 719px) {
    main {
      padding: 0 var(--sp-4) var(--sp-5);
    }
    section {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
