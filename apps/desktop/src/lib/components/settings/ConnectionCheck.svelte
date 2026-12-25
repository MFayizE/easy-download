<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { MeteredStatus } from "../../types";
  import TaskMessage from "./TaskMessage.svelte";

  const COST: Record<MeteredStatus, string> = {
    metered: "Metered, such as a mobile hotspot",
    unmetered: "Not metered",
    unknown: "The system does not say",
  };

  let found = $state.raw<{ ms: number; version: string; cost: string; active: number } | null>(null);
  const task = new Task();

  const check = () =>
    task.run("The download service does not answer.", async () => {
      found = null;
      const start = performance.now();
      const [connection, stats] = await Promise.all([api.getConnectionState(), api.getStats()]);
      if (connection.state !== "connected") {
        throw new Error(connection.state === "starting" ? "It is still starting." : connection.reason);
      }
      found = {
        ms: Math.max(1, Math.round(performance.now() - start)),
        version: connection.daemonVersion,
        cost: COST[stats.meteredStatus ?? "unknown"],
        active: stats.active,
      };
    });
</script>

<div class="setting">
  <span class="hint">Whether the download service answers, and what it knows about this network.</span>
  <button type="button" class="btn" disabled={task.busy} onclick={() => void check()}>
    {task.busy ? "Checking…" : "Check now"}
  </button>
</div>
<TaskMessage {task} />
{#if found}
  <dl class="facts" role="status">
    <dt>Download service</dt>
    <dd>Version {found.version}, answers in {found.ms} ms</dd>
    <dt>Connection</dt>
    <dd>{found.cost}</dd>
    <dt>Downloading now</dt>
    <dd>{found.active}</dd>
  </dl>
{/if}
