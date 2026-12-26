<script lang="ts">
  import BrandMark from "../../brand/BrandMark.svelte";
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import type { NewVersion } from "../../newVersion.svelte";
  import { Task } from "../../task.svelte";
  import type { AppInfoView, PortableStatus, UpdateCheckView } from "../../types";
  import SwitchRow from "./SwitchRow.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    portable,
    newVersion,
    onOpenShortcuts,
  }: {
    portable: PortableStatus | null;
    newVersion: NewVersion;
    onOpenShortcuts: () => void;
  } = $props();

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
      await newVersion.look();
      if (!newVersion.found) return "This is the newest version.";
      // Only a build with the key for it can load and check an update itself.
      const signed = await api.checkForUpdates();
      if (signed.updateAvailable) update = signed;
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
  <SwitchRow
    label="Tell me about new versions"
    hint="Asks GitHub once a day for the newest version. Nothing is installed by itself."
    checked={newVersion.on}
    onChange={(on) => newVersion.setOn(on)}
  />
  <div class="inline">
    <button type="button" class="btn" disabled={updating.busy} onclick={() => void check()}>
      Check for updates
    </button>
    {#if newVersion.found}
      {@const version = newVersion.found}
      <span role="status">Downdeck {version} is available.</span>
      <button
        type="button"
        class="btn"
        onclick={() =>
          void updating.run("The page could not be opened.", () => api.openReleasePage(version))}
      >
        What is new
      </button>
    {/if}
    {#if update}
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
    usage data. While it is idle, it contacts no server but GitHub, once a day, for the number of the
    newest version. You can switch this off above.
  </p>
</section>
