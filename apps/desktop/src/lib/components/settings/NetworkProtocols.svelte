<script lang="ts">
  import { buildBindOptions } from "../../bindOptions";
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { DnsModeDto, NetworkInterfaceDto, NetworkSettingsDto } from "../../types";
  import SettingsForm from "./SettingsForm.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let dnsMode = $state<DnsModeDto>("system");
  let dohEndpoint = $state("");
  let dohBootstrap = $state("");
  let bindInterface = $state("");
  let vpnKillSwitch = $state(false);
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
    };
  });

  void task.run("Could not load the network settings.", async () => {
    const [now, found] = await Promise.all([api.getNetworkSettings(), api.listNetworkInterfaces()]);
    dnsMode = now.dns_mode;
    dohEndpoint = now.doh_endpoint ?? "";
    dohBootstrap = (now.doh_bootstrap_ips ?? []).join(", ");
    bindInterface = now.bind_interface ?? "";
    vpnKillSwitch = now.vpn_kill_switch;
    interfaces = found;
    saved = JSON.stringify(edited);
  });

  const save = () =>
    task.run("Could not save the network settings.", async () => {
      await api.updateNetworkSettings(edited);
      saved = JSON.stringify(edited);
      return "Network settings saved.";
    });
</script>

<section class="panel">
  <h3>DNS and VPN</h3>
  {#if saved === null}
    <TaskMessage {task} />
    <div id={anchor("dns")}></div>
    <div id={anchor("interface")}></div>
  {:else}
    <SettingsForm
      {task}
      changed={JSON.stringify(edited) !== saved}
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
