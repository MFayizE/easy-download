<script lang="ts">
  import { api } from "../ipc";
  import { buildBindOptions } from "../bindOptions";
  import type {
    DnsModeDto,
    NetworkInterfaceDto,
    NetworkSettingsDto,
    VaultConfiguredView,
  } from "../types";

  let loading = $state(true);
  let saving = $state(false);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);

  let dnsMode = $state<DnsModeDto>("system");
  let dohEndpoint = $state("");
  let dohBootstrap = $state("");
  let bindInterface = $state("");
  let vpnKillSwitch = $state(false);
  let interfaces = $state<NetworkInterfaceDto[]>([]);
  let vault = $state<VaultConfiguredView | null>(null);
  const bindOptions = $derived(buildBindOptions(interfaces, bindInterface));

  // Write-only credential inputs (never pre-filled from daemon!)
  let secretDrafts = $state<Record<string, string>>({});

  // Explicit SFTP TOFU host-key approval form
  let tofuHost = $state("");
  let tofuPort = $state(22);
  let tofuKey = $state("");
  let tofuResult = $state<string | null>(null);

  const PROTOCOL_SECRETS: Array<{ kind: keyof VaultConfiguredView; label: string; secret?: boolean }> = [
    { kind: "s3_access_key", label: "S3 / R2 Access Key ID" },
    { kind: "s3_secret_key", label: "S3 / R2 Secret Access Key", secret: true },
    { kind: "hf_token", label: "Hugging Face Bearer Token", secret: true },
    { kind: "github_token", label: "GitHub Token", secret: true },
    { kind: "ssh_private_key", label: "SSH Private Key (OpenSSH PEM)", secret: true },
    { kind: "ssh_passphrase", label: "SSH Key Passphrase", secret: true },
    { kind: "sftp_password", label: "SFTP Password", secret: true },
    { kind: "ftp_password", label: "FTPS / FTP Password", secret: true },
  ];

  async function refresh() {
    loading = true;
    error = null;
    try {
      const [ns, ifaces, pp] = await Promise.all([
        api.getNetworkSettings(),
        api.listNetworkInterfaces(),
        api.getPostprocSettings(),
      ]);
      dnsMode = ns.dns_mode;
      dohEndpoint = ns.doh_endpoint ?? "";
      dohBootstrap = ns.doh_bootstrap_ips.join(", ");
      bindInterface = ns.bind_interface ?? "";
      vpnKillSwitch = ns.vpn_kill_switch;
      interfaces = ifaces;
      vault = pp.vault_configured;
    } catch (err) {
      error =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Could not load network settings.";
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void refresh();
  });

  async function saveNetwork(e: SubmitEvent) {
    e.preventDefault();
    saving = true;
    error = null;
    notice = null;
    try {
      const payload: NetworkSettingsDto = {
        dns_mode: dnsMode,
        doh_endpoint: dnsMode === "custom" ? dohEndpoint.trim() || null : null,
        doh_bootstrap_ips:
          dnsMode === "custom"
            ? dohBootstrap
                .split(",")
                .map((s) => s.trim())
                .filter(Boolean)
            : [],
        bind_interface: bindInterface.trim() || null,
        vpn_kill_switch: vpnKillSwitch,
      };
      await api.updateNetworkSettings(payload);
      notice = "Network & VPN kill-switch settings saved.";
    } catch (err) {
      error =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed to save network settings.";
    } finally {
      saving = false;
    }
  }

  async function saveSecret(kind: string) {
    const val = (secretDrafts[kind] ?? "").trim();
    if (!val) return;
    error = null;
    notice = null;
    try {
      await api.vaultSetSecret({ kind, secret: val });
      secretDrafts = { ...secretDrafts, [kind]: "" };
      const pp = await api.getPostprocSettings();
      vault = pp.vault_configured;
      notice = `Stored ${kind} in write-only vault.`;
    } catch (err) {
      error =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : `Failed storing ${kind}.`;
    }
  }

  async function deleteSecret(kind: string) {
    error = null;
    notice = null;
    try {
      await api.vaultDeleteSecret({ kind });
      const pp = await api.getPostprocSettings();
      vault = pp.vault_configured;
      notice = `Deleted ${kind} from vault.`;
    } catch (err) {
      error =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : `Failed deleting ${kind}.`;
    }
  }

  async function approveTofu() {
    error = null;
    tofuResult = null;
    if (!tofuHost.trim() || !tofuKey.trim()) {
      error = "Enter host and OpenSSH public key line.";
      return;
    }
    try {
      const res = await api.approveSftpHostKey({
        host: tofuHost.trim(),
        port: Number(tofuPort) || 22,
        keyOpenssh: tofuKey.trim(),
      });
      tofuResult = `Pinned ${res.host}:${res.port} — ${res.sha256_fingerprint}`;
      tofuKey = "";
    } catch (err) {
      error =
        err && typeof err === "object" && "message" in err
          ? String((err as { message: unknown }).message)
          : "Failed pinning SSH host key.";
    }
  }
</script>

<div class="net-tab">
  {#if loading}
    <p class="hint">Loading network settings…</p>
  {:else}
    {#if error}
      <p class="err" role="alert">{error}</p>
    {/if}
    {#if notice}
      <p class="ok" role="status">{notice}</p>
    {/if}

    <form class="section" onsubmit={saveNetwork}>
      <h3>DNS-over-HTTPS (DoH)</h3>
      <label class="field">
        <span>Resolver mode</span>
        <select bind:value={dnsMode}>
          <option value="system">System DNS</option>
          <option value="cloudflare">Cloudflare DoH (1.1.1.1)</option>
          <option value="quad9">Quad9 DoH (9.9.9.9)</option>
          <option value="custom">Custom HTTPS endpoint</option>
        </select>
      </label>

      {#if dnsMode === "custom"}
        <div class="grid2">
          <label class="field">
            <span>DoH endpoint (https:// only)</span>
            <input type="url" bind:value={dohEndpoint} placeholder="https://dns.example/dns-query" />
          </label>
          <label class="field">
            <span>Bootstrap IP(s) (comma-separated)</span>
            <input type="text" bind:value={dohBootstrap} placeholder="1.1.1.1, 1.0.0.1" />
          </label>
        </div>
      {/if}

      <h3>VPN Interface Binding &amp; Kill-Switch</h3>
      <label class="field">
        <span>Bind outbound traffic to interface</span>
        <select bind:value={bindInterface}>
          {#each bindOptions as opt (opt.kind + ":" + opt.value)}
            <option value={opt.value}>{opt.label}</option>
          {/each}
        </select>
      </label>

      <label class="check">
        <input type="checkbox" bind:checked={vpnKillSwitch} />
        <span>Fail-closed VPN kill-switch (block all traffic if bound interface drops)</span>
      </label>
      <p class="hint">
        Linux note: device binding via <code>SO_BINDTODEVICE</code> fails closed on <code>EPERM</code> — grant
        <code>CAP_NET_RAW</code> to <code>downdeck-daemon</code> or pick one of the adapter's local IP addresses
        listed above instead. A saved target whose adapter is currently down stays listed as
        <em>[OFFLINE / NOT FOUND]</em> so the armed kill-switch is never silently reset.
      </p>

      <div class="actions">
        <button type="submit" class="btn primary" disabled={saving}>
          {saving ? "Saving…" : "Save network settings"}
        </button>
      </div>
    </form>

    <section class="section">
      <h3>Protocol Credentials (Write-Only Vault)</h3>
      {#if vault?.memory_only}
        <p class="hint">Portable Mode active: credentials stay strictly in RAM for this session only.</p>
      {:else}
        <p class="hint">Stored in the OS keyring. Existing secret values are never returned to the UI.</p>
      {/if}

      {#each PROTOCOL_SECRETS as item (item.kind)}
        {@const configured = Boolean(vault && vault[item.kind])}
        <div class="secret-row">
          <span class="label">
            {item.label}
            <em class={configured ? "badge-ok" : "badge-off"}>{configured ? "Configured" : "Not set"}</em>
          </span>
          <input
            type={item.secret ? "password" : "text"}
            placeholder={configured ? "Replace secret…" : "Enter value…"}
            value={secretDrafts[item.kind] ?? ""}
            oninput={(e) => {
              secretDrafts = { ...secretDrafts, [item.kind]: (e.currentTarget as HTMLInputElement).value };
            }}
          />
          <button type="button" class="btn" onclick={() => saveSecret(item.kind)}>Save</button>
          {#if configured}
            <button type="button" class="btn" onclick={() => deleteSecret(item.kind)}>Clear</button>
          {/if}
        </div>
      {/each}
    </section>

    <section class="section">
      <h3>SFTP Host-Key Approval (TOFU)</h3>
      <p class="hint">
        Pins are written exclusively to app-owned <code>known_hosts</code> (never host <code>~/.ssh</code>).
        Changed keys fail hard with a MITM mismatch error.
      </p>
      <div class="grid2">
        <label class="field">
          <span>Host</span>
          <input type="text" bind:value={tofuHost} placeholder="files.example.org" />
        </label>
        <label class="field">
          <span>Port</span>
          <input type="number" min="1" max="65535" bind:value={tofuPort} />
        </label>
      </div>
      <label class="field">
        <span>OpenSSH public key (verify SHA-256 fingerprint out-of-band first)</span>
        <input type="text" bind:value={tofuKey} placeholder="ssh-ed25519 AAAAC3NzaC1lZDI1NTE5..." />
      </label>
      <div class="actions">
        <button type="button" class="btn primary" onclick={approveTofu}>Pin host key</button>
      </div>
      {#if tofuResult}
        <p class="ok">{tofuResult}</p>
      {/if}
    </section>
  {/if}
</div>

<style>
  .net-tab { display: flex; flex-direction: column; gap: var(--sp-3); }
  .section { display: flex; flex-direction: column; gap: var(--sp-2); padding-bottom: var(--sp-3); border-bottom: 1px solid var(--border-subtle); }
  h3 { margin: 0; font-size: 13px; font-weight: 600; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--sp-2); }
  .field { display: flex; flex-direction: column; gap: 4px; font-size: 12px; }
  .check { display: flex; align-items: center; gap: var(--sp-2); font-size: 12px; }
  .secret-row { display: grid; grid-template-columns: 1.4fr 1.6fr auto auto; gap: var(--sp-2); align-items: center; font-size: 12px; }
  .label { display: flex; align-items: center; gap: var(--sp-2); }
  .badge-ok { font-style: normal; font-size: 11px; color: var(--status-ok); }
  .badge-off { font-style: normal; font-size: 11px; color: var(--text-muted); }
  .hint { margin: 0; font-size: 11px; color: var(--text-muted); }
  .err { margin: 0; font-size: 12px; color: var(--status-danger); }
  .ok { margin: 0; font-size: 12px; color: var(--status-ok); }
  .actions { display: flex; justify-content: flex-end; gap: var(--sp-2); }
  input, select { height: 28px; padding: 0 8px; border: 1px solid var(--border-subtle); border-radius: var(--radius-sm); background: var(--bg-surface); color: var(--text-primary); font-size: 12px; }
  .btn { height: 28px; padding: 0 10px; border: 1px solid var(--border-subtle); border-radius: var(--radius-sm); background: var(--bg-surface); color: var(--text-primary); cursor: pointer; font-size: 12px; }
  .btn.primary { background: var(--accent); color: var(--accent-text); border-color: var(--accent); }
</style>
