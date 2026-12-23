<script lang="ts">
  import { buildBindOptions } from "../bindOptions";
  import { api } from "../ipc";
  import { anchor } from "../settingsIndex";
  import { Task } from "../task.svelte";
  import type { DnsModeDto, NetworkInterfaceDto } from "../types";
  import TaskMessage from "./settings/TaskMessage.svelte";

  let dnsMode = $state<DnsModeDto>("system");
  let dohEndpoint = $state("");
  let dohBootstrap = $state("");
  let bindInterface = $state("");
  let vpnKillSwitch = $state(false);
  let interfaces = $state.raw<NetworkInterfaceDto[]>([]);
  // The form shows only after the settings are read: saving the defaults would turn off the
  // kill switch.
  let loaded = $state(false);
  const bindOptions = $derived(buildBindOptions(interfaces, bindInterface));
  const task = new Task();

  void task.run("Could not load the network settings.", async () => {
    const [saved, found] = await Promise.all([
      api.getNetworkSettings(),
      api.listNetworkInterfaces(),
    ]);
    dnsMode = saved.dns_mode;
    dohEndpoint = saved.doh_endpoint ?? "";
    dohBootstrap = saved.doh_bootstrap_ips.join(", ");
    bindInterface = saved.bind_interface ?? "";
    vpnKillSwitch = saved.vpn_kill_switch;
    interfaces = found;
    loaded = true;
  });

  function onsubmit(e: SubmitEvent) {
    e.preventDefault();
    const custom = dnsMode === "custom";
    void task.run("Could not save the network settings.", async () => {
      await api.updateNetworkSettings({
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
      });
      return "Network settings saved.";
    });
  }
</script>

<form class="panel" {onsubmit}>
  <div class="stack" id={anchor("dns")}>
    <h3>DNS over HTTPS</h3>
    {#if loaded}
      <label class="field">
        <span>Who resolves names</span>
        <select bind:value={dnsMode}>
          <option value="system">The system</option>
          <option value="cloudflare">Cloudflare, over HTTPS (1.1.1.1)</option>
          <option value="quad9">Quad9, over HTTPS (9.9.9.9)</option>
          <option value="custom">Another HTTPS server</option>
        </select>
      </label>
      {#if dnsMode === "custom"}
        <div class="grid2">
          <label class="field">
            <span>Address (https:// only)</span>
            <input type="url" bind:value={dohEndpoint} placeholder="https://dns.example/dns-query" />
          </label>
          <label class="field">
            <span>IP addresses of the server, with commas between them</span>
            <input type="text" bind:value={dohBootstrap} placeholder="1.1.1.1, 1.0.0.1" />
          </label>
        </div>
      {/if}
    {/if}
  </div>

  <div class="stack" id={anchor("interface")}>
    <h3>Network interface and VPN kill switch</h3>
    {#if loaded}
      <label class="field">
        <span>Bind outbound traffic to interface</span>
        <select bind:value={bindInterface}>
          {#each bindOptions as option (option.kind + ":" + option.value)}
            <option value={option.value}>{option.label}</option>
          {/each}
        </select>
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={vpnKillSwitch} />
        <span>Kill switch: stop all transfers when this interface is gone, for example when a VPN drops</span>
      </label>
      <p class="hint">
        An interface that is down now stays in the list as <em>[OFFLINE / NOT FOUND]</em>, so an armed
        kill switch is never reset by mistake.
      </p>
      <details class="advanced">
        <summary>Advanced: binding on Linux</summary>
        <p class="hint">
          Binding to a device (<code>SO_BINDTODEVICE</code>) needs the <code>CAP_NET_RAW</code>
          capability for <code>downdeck-daemon</code>; without it, transfers stop with
          <code>EPERM</code>. One of the local IP addresses in the list works without it.
        </p>
      </details>
    {/if}
  </div>

  <TaskMessage {task} />
  {#if loaded}
    <div class="actions">
      <button type="submit" class="btn primary" disabled={task.busy}>Save network settings</button>
    </div>
  {/if}
</form>
