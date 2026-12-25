<script lang="ts">
  import { untrack } from "svelte";
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { Http3Mode, ScheduleConfigDto, SettingsViewDto } from "../../types";
  import NetworkProtocolsTab from "../NetworkProtocolsTab.svelte";
  import ScheduleEditor from "../ScheduleEditor.svelte";
  import DaemonForm, { type SaveSettings } from "./DaemonForm.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    settings,
    onSave,
    onChanged,
  }: { settings: SettingsViewDto; onSave: SaveSettings; onChanged: () => void } = $props();

  const BYTES_PER_MB = 1_000_000;
  const saved = untrack(() => settings);
  let limitMb = $state<number | null>(
    saved.globalMaxBps === null ? null : saved.globalMaxBps / BYTES_PER_MB,
  );
  let maxConcurrent = $state(saved.maxConcurrentDownloads);
  let maxConns = $state(saved.defaultMaxConnsPerDownload);
  let writeBufferMb = $state(saved.writeBufferMb);
  let http3Mode = $state<Http3Mode>(saved.http3Mode);
  let sqliteFull = $state(saved.sqliteSynchronousFull);
  let pauseOnMetered = $state(saved.pauseOnMetered);

  let schedule = $state.raw<ScheduleConfigDto | null>(null);
  const loading = new Task();
  void loading.run("Could not load the schedule.", async () => {
    schedule = await api.getSchedule();
  });

  let diagBusy = $state(false);
  let diag = $state<{
    latencyMs: number;
    daemonVersion: string;
    http3: string;
    metered: string;
    active: number;
    folder: string;
  } | null>(null);

  async function runDiagnostics() {
    if (diagBusy) return;
    diagBusy = true;
    try {
      const t0 = performance.now();
      const [conn, stats] = await Promise.all([api.getConnectionState(), api.getStats()]);
      const latencyMs = Math.max(1, Math.round(performance.now() - t0));
      diag = {
        latencyMs,
        daemonVersion: conn.state === "connected" ? `v${conn.daemonVersion}` : conn.state,
        http3: settings.http3Mode,
        metered: stats.meteredStatus,
        active: stats.active,
        folder: settings.defaultDestDir,
      };
    } catch {
      diag = null;
    } finally {
      diagBusy = false;
    }
  }

  /** A number field that is empty or out of range keeps the browser from sending the form. */
  const limitBps = $derived(limitMb && limitMb > 0 ? Math.round(limitMb * BYTES_PER_MB) : null);
</script>

<section class="panel">
  <h3>Speed and connections</h3>
  <DaemonForm
    {settings}
    edited={{
      globalMaxBps: limitBps,
      maxConcurrentDownloads: maxConcurrent,
      defaultMaxConnsPerDownload: maxConns,
      writeBufferMb,
      http3Mode,
      sqliteSynchronousFull: sqliteFull,
      pauseOnMetered,
    }}
    {onSave}
  >
    <div class="grid2">
      <label class="field" id={anchor("limit")}>
        <span>Speed limit in MB/s (empty: none)</span>
        <input type="number" min="0" step="any" bind:value={limitMb} placeholder="No limit" />
      </label>
      <label class="field" id={anchor("concurrent")}>
        <span>Downloads at the same time (1–16)</span>
        <input type="number" min="1" max="16" required bind:value={maxConcurrent} />
      </label>
      <label class="field" id={anchor("connections")}>
        <span>Connections per download (1–16)</span>
        <input type="number" min="1" max="16" required bind:value={maxConns} />
      </label>
      <label class="field" id={anchor("http3")}>
        <span>HTTP/3</span>
        <select bind:value={http3Mode}>
          <option value="auto">Automatic</option>
          <option value="prefer">Prefer HTTP/3</option>
          <option value="disabled">Off</option>
        </select>
      </label>
    </div>
    <label class="check" id={anchor("metered")}>
      <input type="checkbox" bind:checked={pauseOnMetered} />
      <span>Pause downloads on metered connections, such as a mobile hotspot, and resume them afterwards</span>
    </label>
    <details class="advanced">
      <summary>Advanced</summary>
      <div class="stack">
        <label class="field" id={anchor("write-buffer")}>
          <span>Write buffer in MiB (4–32)</span>
          <input type="number" min="4" max="32" required bind:value={writeBufferMb} />
        </label>
        <label class="check" id={anchor("sqlite")}>
          <input type="checkbox" bind:checked={sqliteFull} />
          <span>
            Wait for every database write (<code>synchronous=FULL</code>). Slower, but safer when the
            power fails.
          </span>
        </label>
      </div>
    </details>
  </DaemonForm>
</section>

<section class="panel" id={anchor("schedule")}>
  <h3>Weekly schedule</h3>
  <TaskMessage task={loading} />
  {#if schedule}
    <ScheduleEditor
      {schedule}
      onSave={async (next) => {
        schedule = await api.updateSchedule(next);
        onChanged();
      }}
    />
  {/if}
</section>

<section class="panel" id="network-diagnostics">
  <div class="diag-head">
    <div>
      <h3>Connection & engine diagnostics</h3>
      <p class="hint">Check local IPC latency, active HTTP/3 mode, metered status, and storage target.</p>
    </div>
    <button type="button" class="btn small" disabled={diagBusy} onclick={() => void runDiagnostics()}>
      {diagBusy ? "Checking…" : "Run check"}
    </button>
  </div>
  {#if diag}
    <dl class="diag-grid">
      <dt>IPC round-trip</dt>
      <dd class="num">{diag.latencyMs} ms</dd>
      <dt>Daemon</dt>
      <dd class="mono">{diag.daemonVersion}</dd>
      <dt>HTTP/3 mode</dt>
      <dd>{diag.http3}</dd>
      <dt>Connection cost</dt>
      <dd>{diag.metered}</dd>
      <dt>Active transfers</dt>
      <dd class="num">{diag.active}</dd>
      <dt>Download folder</dt>
      <dd class="mono ellipsis" title={diag.folder}>{diag.folder}</dd>
    </dl>
  {/if}
</section>

<NetworkProtocolsTab />

<style>
  .diag-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--sp-3);
  }
  .diag-head h3 {
    margin: 0 0 2px;
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .diag-grid {
    margin: 0;
    display: grid;
    grid-template-columns: 140px minmax(0, 1fr);
    gap: 6px var(--sp-3);
    font-size: var(--fs-sm);
  }
  .diag-grid dt {
    color: var(--text-muted);
  }
  .diag-grid dd {
    margin: 0;
    min-width: 0;
    text-align: left;
  }
</style>
