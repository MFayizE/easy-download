<script lang="ts">
  import { buildBindOptions } from "../../bindOptions";
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type {
    DnsModeDto,
    NetworkInterfaceDto,
    NetworkSettingsDto,
    ProxySettingsDto,
  } from "../../types";
  import PasswordInput from "../PasswordInput.svelte";
  import SettingsForm from "./SettingsForm.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let dnsMode = $state<DnsModeDto>("system");
  let dohEndpoint = $state("");
  let dohBootstrap = $state("");
  let bindInterface = $state("");
  let vpnKillSwitch = $state(false);
  let findPeers = $state(true);
  let proxyScheme = $state<ProxySettingsDto["scheme"] | "">("");
  let proxyHost = $state("");
  let proxyPort = $state<number | null>(null);
  let proxyUser = $state("");
  // Never filled from the daemon: it only says whether there is one.
  let proxyPassword = $state("");
  let hasProxyPassword = $state(false);
  let interfaces = $state.raw<NetworkInterfaceDto[]>([]);
  // The form shows only after the settings are read: saving the defaults would turn off the
  // kill switch.
  let saved = $state<string | null>(null);
  const bindOptions = $derived(buildBindOptions(interfaces, bindInterface));
  const task = new Task();

  const edited = $derived.by((): NetworkSettingsDto => {
    const custom = dnsMode === "custom";
    return {
      dns_mode: dnsMode,
      doh_endpoint: (custom && dohEndpoint.trim()) || null,
      doh_bootstrap_ips: custom
        ? dohBootstrap
            .split(",")
            .map((ip) => ip.trim())
            .filter(Boolean)
        : [],
      bind_interface: bindInterface.trim() || null,
      vpn_kill_switch: vpnKillSwitch,
      no_dht: !findPeers,
      proxy: proxyScheme && {
        scheme: proxyScheme,
        host: proxyHost.trim(),
        port: proxyPort ?? 0,
        username: proxyUser.trim() || null,
      } || null,
    };
  });

  void task.run("Could not load the network settings.", async () => {
    const [now, found, { vault_configured }] = await Promise.all([
      api.getNetworkSettings(),
      api.listNetworkInterfaces(),
      api.getPostprocSettings(),
    ]);
    dnsMode = now.dns_mode;
    dohEndpoint = now.doh_endpoint ?? "";
    dohBootstrap = (now.doh_bootstrap_ips ?? []).join(", ");
    bindInterface = now.bind_interface ?? "";
    vpnKillSwitch = now.vpn_kill_switch;
    findPeers = !now.no_dht;
    proxyScheme = now.proxy?.scheme ?? "";
    proxyHost = now.proxy?.host ?? "";
    proxyPort = now.proxy?.port ?? null;
    proxyUser = now.proxy?.username ?? "";
    hasProxyPassword = vault_configured.proxy_password;
    interfaces = found;
    saved = JSON.stringify(edited);
  });

  const save = () =>
    task.run("Could not save the network settings.", async () => {
      const kind = "proxy_password";
      const secret = proxyPassword;
      const named = edited.proxy?.username != null;
      // Not kept after a failure either.
      proxyPassword = "";
      await api.updateNetworkSettings(edited);
      saved = JSON.stringify(edited);
      if (named && secret) await api.vaultSetSecret({ kind, secret });
      else if (!named && hasProxyPassword) await api.vaultDeleteSecret({ kind });
      hasProxyPassword = named && (hasProxyPassword || secret !== "");
      return "Network settings saved.";
    });
</script>

<section class="panel">
  <h3>DNS, proxy and VPN</h3>
  {#if saved === null}
    <TaskMessage {task} />
    <div id={anchor("dns")}></div>
    <div id={anchor("proxy")}></div>
    <div id={anchor("interface")}></div>
    <div id={anchor("dht")}></div>
  {:else}
    <SettingsForm
      {task}
      changed={JSON.stringify(edited) !== saved || proxyPassword !== ""}
      save="Save network settings"
      onSave={() => void save()}
    >
      <label class="field" id={anchor("dns")}>
        <span>Who looks up the addresses of websites</span>
        <select bind:value={dnsMode}>
          <option value="system">This computer, as set up in the system</option>
          <option value="cloudflare">Cloudflare, over HTTPS (1.1.1.1)</option>
          <option value="quad9">Quad9, over HTTPS (9.9.9.9)</option>
          <option value="custom">Another HTTPS server…</option>
        </select>
      </label>
      {#if dnsMode === "custom"}
        <div class="grid2">
          <label class="field">
            <span>Address of the server</span>
            <input type="url" bind:value={dohEndpoint} placeholder="https://dns.example/dns-query" />
          </label>
          <label class="field">
            <span>Its IP addresses <span class="optional">with commas between</span></span>
            <input type="text" bind:value={dohBootstrap} placeholder="1.1.1.1, 1.0.0.1" />
          </label>
        </div>
      {/if}

      <label class="field" id={anchor("proxy")}>
        <span>Proxy</span>
        <select bind:value={proxyScheme}>
          <option value="">None</option>
          <option value="http">HTTP proxy</option>
          <option value="https">HTTPS proxy</option>
          <option value="socks5h">SOCKS5 proxy</option>
          {#if proxyScheme === "socks5"}
            <option value="socks5">SOCKS5 proxy, names are looked up here</option>
          {/if}
        </select>
      </label>
      {#if proxyScheme}
        <div class="grid2">
          <label class="field">
            <span>Server</span>
            <input type="text" required bind:value={proxyHost} placeholder="proxy.example" />
          </label>
          <label class="field">
            <span>Port</span>
            <input type="number" min="1" max="65535" required bind:value={proxyPort} />
          </label>
          <label class="field">
            <span>Name <span class="optional">if it asks for one</span></span>
            <input type="text" autocomplete="off" spellcheck="false" bind:value={proxyUser} />
          </label>
          {#if proxyUser.trim()}
            <div class="field">
              <label for="proxy-password">Password</label>
              <PasswordInput
                id="proxy-password"
                bind:value={proxyPassword}
                placeholder={hasProxyPassword ? "Saved. Replace…" : ""}
              />
            </div>
          {/if}
        </div>
        <p class="hint">
          Every download uses it, except those in your own network. When it does not answer,
          downloads wait. What runs now changes over at its next connection.
        </p>
      {/if}

      <label class="field" id={anchor("interface")}>
        <span>Download only through this network interface</span>
        <select bind:value={bindInterface}>
          {#each bindOptions as option (option.kind + ":" + option.value)}
            <option value={option.value}>{option.label}</option>
          {/each}
        </select>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={vpnKillSwitch} />
        <span>Stop all downloads when this interface is gone, for example when a VPN drops</span>
      </label>
      <label class="check" id={anchor("dht")}>
        <input type="checkbox" bind:checked={findPeers} />
        <span>
          Find people with the same torrent in the public network (DHT). Never used with a proxy or
          with the switch above.
        </span>
      </label>
      <details class="advanced">
        <summary>About interfaces on Linux</summary>
        <p class="hint">
          Binding to a device (<code>SO_BINDTODEVICE</code>) needs the <code>CAP_NET_RAW</code>
          capability for <code>downdeck-daemon</code>; without it, transfers stop with
          <code>EPERM</code>. One of the local IP addresses in the list works without it.
        </p>
      </details>
    </SettingsForm>
  {/if}
</section>
