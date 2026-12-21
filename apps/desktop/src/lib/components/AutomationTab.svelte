<script lang="ts">
  import { api } from "../ipc";
  import type { PostProcSettingsDto, VaultConfiguredView } from "../types";

  let {
    mediaPlayerPath,
    clipboardMonitor,
    onUpdatePrefs,
  }: {
    mediaPlayerPath: string | null;
    clipboardMonitor: boolean;
    onUpdatePrefs: (patch: { mediaPlayerPath?: string | null; clipboardMonitor?: boolean }) => Promise<void>;
  } = $props();

  let settings = $state<PostProcSettingsDto>({
    sibling_checksum_autofetch: false,
    auto_extract: false,
    delete_archive_after_extract: false,
    av: { enabled: false, engine: "defender", executable: null },
    virustotal_enabled: false,
    hook: { enabled: false, executable: "", args_template: [], timeout_secs: 60 },
    webhooks: [],
  });
  let vault = $state<VaultConfiguredView>({
    virustotal_api_key: false,
    webhooks: [],
    archive_passwords: [],
    s3_access_key: false,
    s3_secret_key: false,
    hf_token: false,
    github_token: false,
    ssh_private_key: false,
    ssh_passphrase: false,
    sftp_password: false,
    ftp_password: false,
    memory_only: false,
  });
  let vtKeyInput = $state("");
  let hookArgsText = $state("");
  let whName = $state("");
  let whTemplate = $state("generic_json");
  let whSecretUrl = $state("");
  let busy = $state(false);
  let msg = $state<string | null>(null);
  let err = $state<string | null>(null);

  async function loadAll() {
    try {
      const view = await api.getPostprocSettings();
      settings = view.settings;
      vault = view.vault_configured;
      hookArgsText = view.settings.hook.args_template.join("\n");
    } catch (e) {
      err = (e as { message?: string } | null)?.message ?? "Could not load automation settings.";
    }
  }

  $effect(() => {
    void loadAll();
  });

  async function saveSettings() {
    busy = true;
    err = null;
    msg = null;
    try {
      const payload: PostProcSettingsDto = {
        ...settings,
        hook: {
          ...settings.hook,
          args_template: hookArgsText
            .split(/\r?\n/)
            .map((s) => s.trim())
            .filter(Boolean),
        },
      };
      const view = await api.updatePostprocSettings(payload);
      settings = view.settings;
      vault = view.vault_configured;
      msg = "Automation settings saved.";
    } catch (e) {
      err = (e as { message?: string } | null)?.message ?? "Failed saving automation settings.";
    } finally {
      busy = false;
    }
  }

  async function saveVtKey() {
    if (!vtKeyInput.trim()) return;
    busy = true;
    err = null;
    msg = null;
    try {
      await api.vaultSetSecret({ kind: "virustotal_api_key", secret: vtKeyInput.trim() });
      vtKeyInput = "";
      await loadAll();
      msg = vault.memory_only
        ? "VirusTotal key stored in session RAM only (Portable Mode)."
        : "VirusTotal key saved in OS credential vault.";
    } catch (e) {
      err = (e as { message?: string } | null)?.message ?? "Could not save API key.";
    } finally {
      busy = false;
    }
  }

  async function clearVtKey() {
    busy = true;
    try {
      await api.vaultDeleteSecret({ kind: "virustotal_api_key" });
      await loadAll();
      msg = "VirusTotal key removed.";
    } finally {
      busy = false;
    }
  }

  async function pickHookExe() {
    const res = await api.pickFile();
    if (res.path) settings = { ...settings, hook: { ...settings.hook, executable: res.path } };
  }

  async function pickPlayer() {
    const res = await api.pickFile();
    if (res.path) await onUpdatePrefs({ mediaPlayerPath: res.path });
  }

  async function addWebhook() {
    if (!whName.trim() || !whSecretUrl.trim()) return;
    busy = true;
    err = null;
    try {
      await api.vaultSetSecret({
        kind: "webhook",
        label: whName.trim(),
        secret: whSecretUrl.trim(),
      });
      settings = {
        ...settings,
        webhooks: [
          ...settings.webhooks.filter((w) => w.name !== whName.trim()),
          { name: whName.trim(), enabled: true, template: whTemplate },
        ],
      };
      whName = "";
      whSecretUrl = "";
      await saveSettings();
    } catch (e) {
      err = (e as { message?: string } | null)?.message ?? "Could not save webhook.";
    } finally {
      busy = false;
    }
  }
</script>

<div class="auto-panel">
  {#if err}<p class="banner danger" role="alert">{err}</p>{/if}
  {#if msg}<p class="banner ok" role="status">{msg}</p>{/if}

  <section class="group">
    <h3>Checks & Extraction</h3>
    <label class="check">
      <input type="checkbox" bind:checked={settings.sibling_checksum_autofetch} />
      <span>Auto-fetch same-origin sibling checksums (`.sha256` / `.sha512`, zero auth)</span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={settings.auto_extract} />
      <span>Auto-extract safe archives after completion</span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={settings.delete_archive_after_extract} />
      <span>Delete archive after extract (blocked if external checksum fails)</span>
    </label>
  </section>

  <section class="group">
    <h3>Antivirus & Hash-Only VirusTotal</h3>
    <label class="check">
      <input type="checkbox" bind:checked={settings.av.enabled} />
      <span>Scan completed downloads with local AV CLI</span>
    </label>
    <label class="check">
      <input type="checkbox" bind:checked={settings.virustotal_enabled} />
      <span>VirusTotal v3 hash-only lookup (SHA-256 GET only — zero file uploads)</span>
    </label>
    <div class="inline-row">
      <input
        type="password"
        bind:value={vtKeyInput}
        placeholder={vault.virustotal_api_key ? "Configured (enter to replace)" : "VirusTotal API key"}
        autocomplete="off"
      />
      <button type="button" class="btn" disabled={busy || !vtKeyInput.trim()} onclick={() => void saveVtKey()}>
        Save key
      </button>
      {#if vault.virustotal_api_key}
        <button type="button" class="btn" disabled={busy} onclick={() => void clearVtKey()}>Clear</button>
      {/if}
    </div>
    <p class="hint">
      Status: {vault.virustotal_api_key ? "Configured" : "Not set"} ·
      {vault.memory_only ? "Session RAM only (Portable Mode)" : "OS credential vault (write-only)"}
    </p>
  </section>

  <section class="group">
    <h3>User Hook (`argv`-only, zero shell)</h3>
    <label class="check">
      <input type="checkbox" bind:checked={settings.hook.enabled} />
      <span>Run executable after completion</span>
    </label>
    <div class="inline-row">
      <input type="text" readonly value={settings.hook.executable} placeholder="No executable chosen" />
      <button type="button" class="btn" onclick={() => void pickHookExe()}>Browse…</button>
    </div>
    <label class="stack">
      <span>Discrete args (one per line: {`{file}`}, {`{dir}`}, {`{filename}`}, {`{sha256}`}, {`{blake3}`})</span>
      <textarea rows="3" bind:value={hookArgsText}></textarea>
    </label>
  </section>

  <section class="group">
    <h3>Webhooks (SSRF-safe, secret URLs in vault)</h3>
    <div class="inline-row">
      <input type="text" bind:value={whName} placeholder="Label (e.g. discord)" />
      <select bind:value={whTemplate}>
        <option value="generic_json">Generic JSON</option>
        <option value="discord">Discord</option>
        <option value="telegram">Telegram</option>
        <option value="ntfy">Ntfy</option>
      </select>
      <input type="password" bind:value={whSecretUrl} placeholder="https:// webhook URL" autocomplete="off" />
      <button type="button" class="btn" disabled={busy || !whName.trim() || !whSecretUrl.trim()} onclick={() => void addWebhook()}>
        Add
      </button>
    </div>
  </section>

  <section class="group">
    <h3>Media Player & Clipboard Monitor</h3>
    <div class="inline-row">
      <input type="text" readonly value={mediaPlayerPath ?? ""} placeholder="System default player" />
      <button type="button" class="btn" onclick={() => void pickPlayer()}>Browse…</button>
      {#if mediaPlayerPath}
        <button type="button" class="btn" onclick={() => void onUpdatePrefs({ mediaPlayerPath: null })}>Clear</button>
      {/if}
    </div>
    <label class="check">
      <input
        type="checkbox"
        checked={clipboardMonitor}
        onchange={(e) =>
          void onUpdatePrefs({
            clipboardMonitor: (e.currentTarget as HTMLInputElement).checked,
          })}
      />
      <span>Monitor clipboard for copied HTTP/HTTPS URLs (Rust-only, prompts before adding)</span>
    </label>
  </section>

  <div class="save-row">
    <button type="button" class="btn primary" disabled={busy} onclick={() => void saveSettings()}>
      Save automation settings
    </button>
  </div>
</div>

<style>
  .auto-panel {
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .group {
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 8px;
    background: var(--bg-app);
  }
  h3 {
    margin: 0;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
  }
  .check {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 12px;
    color: var(--text-primary);
  }
  .inline-row {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .inline-row input,
  .inline-row select,
  textarea {
    flex: 1;
    min-width: 0;
    padding: 5px 8px;
    font-size: 12px;
    background: var(--bg-surface);
    color: var(--text-primary);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 4px;
    font-size: 11px;
    color: var(--text-secondary);
  }
  .hint {
    margin: 0;
    font-size: 11px;
    color: var(--text-secondary);
  }
  .btn {
    padding: 5px 10px;
    font-size: 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
    background: var(--bg-surface);
    color: var(--text-primary);
    cursor: pointer;
    white-space: nowrap;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
    border-color: var(--accent);
  }
  .save-row {
    display: flex;
    justify-content: flex-end;
  }
  .banner {
    margin: 0;
    padding: 6px 10px;
    font-size: 12px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border-subtle);
  }
  .banner.danger {
    color: var(--status-danger);
    border-color: var(--status-danger);
  }
  .banner.ok {
    color: var(--status-ok);
    border-color: var(--status-ok);
  }
</style>
