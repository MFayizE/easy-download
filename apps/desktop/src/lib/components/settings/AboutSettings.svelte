<script lang="ts">
  import BrandMark from "../../brand/BrandMark.svelte";
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { AppInfoView, PortableStatus, UpdateCheckView } from "../../types";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    portable,
    onOpenShortcuts,
  }: { portable: PortableStatus | null; onOpenShortcuts: () => void } = $props();

  let info = $state.raw<AppInfoView | null>(null);
  let update = $state.raw<UpdateCheckView | null>(null);
  let downloaded = $state(false);
  const version = new Task();
  const updating = new Task();
  const log = new Task();

  void version.run("The versions could not be read.", async () => {
    info = await api.getAppInfo();
  });

  const check = () =>
    updating.run("Could not check for updates.", async () => {
      downloaded = false;
      update = null;
      update = await api.checkForUpdates();
    });

  const download = () =>
    updating.run("Could not download the update.", async () => {
      await api.downloadUpdate();
      downloaded = true;
      return "The update is downloading. Its signature is checked before you can open it.";
    });
</script>

<section class="panel" id={anchor("version")}>
  <div><BrandMark wordmark size={30} /></div>
  <TaskMessage task={version} />
  <dl class="facts">
    <dt>Version</dt>
    <dd>{info?.desktopVersion ?? "…"}</dd>
    <dt>Download service</dt>
    <dd>{info ? (info.daemonVersion ?? "Not connected") : "…"}</dd>
    <dt>System</dt>
    <dd>{info ? `${info.os} (${info.arch})` : (portable?.platform ?? "…")}</dd>
    <dt>Mode</dt>
    <dd>{portable?.portable ? "Portable" : "Installed"}</dd>
    {#if portable?.dataDir}
      <dt>Data folder</dt>
      <dd class="mono">{portable.dataDir}</dd>
    {/if}
  </dl>
  {#if portable?.caveat}<p class="message warn">{portable.caveat}</p>{/if}
  <div class="inline" id={anchor("log")}>
    <button
      type="button"
      class="btn"
      onclick={() => void log.run("The log could not be shown.", () => api.openLogFolder())}
    >
      Show the log
    </button>
    <span class="hint">Helps to find a fault. It holds no passwords and no complete links.</span>
  </div>
  <TaskMessage task={log} />
</section>

<section class="panel" id={anchor("updates")}>
  <h3>Updates</h3>
  <div class="inline">
    <button type="button" class="btn" disabled={updating.busy} onclick={() => void check()}>
      Check for updates
    </button>
    {#if update?.updateAvailable}
      <button
        type="button"
        class="btn primary"
        disabled={updating.busy}
        onclick={() => void download()}
      >
        Download update
      </button>
      {#if downloaded}
        <button
          type="button"
          class="btn"
          disabled={updating.busy}
          onclick={() =>
            void updating.run("Could not open the installer.", async () => {
              await api.openDownloadedUpdate();
            })}
        >
          Open installer
        </button>
      {/if}
    {/if}
  </div>
  <TaskMessage task={updating} />
  {#if update}<p class="hint" role="status">{update.message} (key: {update.keyStatus})</p>{/if}
</section>

<section class="panel" id={anchor("shortcuts")}>
  <h3>Keyboard shortcuts</h3>
  <div class="inline">
    <button type="button" class="btn" onclick={onOpenShortcuts}>
      Show shortcuts <kbd>F1</kbd>
    </button>
  </div>
</section>

<section class="panel" id={anchor("licenses")}>
  <h3>Licenses and privacy</h3>
  <dl class="facts">
    <dt>Downdeck</dt>
    <dd>MIT OR Apache-2.0</dd>
    <dt>Manrope typeface</dt>
    <dd>SIL Open Font License 1.1</dd>
    <dt>Feather icons</dt>
    <dd>MIT</dd>
  </dl>
  <p class="hint">
    The full texts are in the <code>licenses</code> folder of the installation. Downdeck collects no
    usage data and contacts no server while it is idle.
  </p>
</section>
