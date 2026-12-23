<script lang="ts">
  import { api } from "../../ipc";
  import { Task } from "../../task.svelte";
  import type { NativeHostPlanView, NativeHostStatusRowView } from "../../types";
  import TaskMessage from "./TaskMessage.svelte";

  const STATES: Record<string, string> = {
    installed: "Connected",
    absent: "Not connected",
    stale: "Needs repair",
    foreign: "Used by another program",
    unsupported_sandbox: "Not possible (sandboxed browser)",
  };

  let rows = $state.raw<NativeHostStatusRowView[]>([]);
  /** The change that waits for the consent of the user. No `browsers` means all. */
  let pending = $state.raw<{ plan: NativeHostPlanView; browsers?: string[] } | null>(null);
  const task = new Task();

  const readStatus = async () => {
    rows = await api.nativeHostStatus();
  };
  void task.run("The browsers could not be checked.", readStatus);

  const preview = (browsers?: string[]) =>
    task.run("The plan could not be made.", async () => {
      const plan = await api.nativeHostInstallPlan(browsers);
      pending = { plan, ...(browsers && { browsers }) };
    });

  const install = () =>
    task.run("The browser could not be connected.", async () => {
      await api.nativeHostInstall({
        ...(pending?.browsers && { browsers: pending.browsers }),
        confirmed: true,
      });
      pending = null;
      await readStatus();
      return "The browser is connected. Install the extension there if you have not done so.";
    });

  const uninstall = (browser: string) =>
    task.run("The connection could not be removed.", async () => {
      await api.nativeHostUninstall({ browsers: [browser], confirmed: true });
      await readStatus();
      return "The connection was removed.";
    });
</script>

<p class="hint">
  The extension talks to Downdeck through a small entry in the settings of each browser, for your
  user only. Nothing changes until you have seen the plan and agreed to it.
</p>
<TaskMessage {task} />

<ul>
  {#each rows as row (row.browser)}
    <li>
      <strong>{row.browser}</strong>
      <span
        class="badge"
        class:ok={row.state === "installed"}
        class:warn={row.state === "stale"}
        class:err={row.state === "foreign" || row.state === "unsupported_sandbox"}
      >
        {STATES[row.state] ?? row.state}
      </span>
      <span class="hint ellipsis detail" title={row.detail}>{row.detail}</span>
      {#if row.state === "stale"}
        <button
          type="button"
          class="btn small"
          disabled={task.busy}
          onclick={() => void preview([row.browser])}
        >
          Repair…
        </button>
      {/if}
      {#if row.state === "installed" || row.state === "stale"}
        <button
          type="button"
          class="btn small"
          disabled={task.busy}
          onclick={() => void uninstall(row.browser)}
        >
          Disconnect
        </button>
      {/if}
    </li>
  {/each}
</ul>

{#if pending}
  <div class="plan" role="region" aria-label="Pending browser integration plan">
    <strong>This will be changed ({pending.plan.mode} mode)</strong>
    <span class="hint">Program: <span class="mono">{pending.plan.hostTargetPath}</span></span>
    <ul class="steps">
      {#each pending.plan.actions as action (action)}<li class="mono">{action}</li>{/each}
    </ul>
    {#if pending.plan.skippedForeign.length > 0}
      <p class="hint">
        Left alone, because another program made them: {pending.plan.skippedForeign.join(", ")}
      </p>
    {/if}
    <div class="actions">
      <button type="button" class="btn" onclick={() => (pending = null)}>Cancel</button>
      <button
        type="button"
        class="btn primary"
        disabled={task.busy}
        onclick={() => void install()}
      >
        Confirm &amp; install
      </button>
    </div>
  </div>
{:else}
  <div class="actions">
    <button
      type="button"
      class="btn"
      disabled={task.busy}
      onclick={() => void task.run("The browsers could not be checked.", readStatus)}
    >
      Check again
    </button>
    <button
      type="button"
      class="btn primary"
      disabled={task.busy}
      onclick={() => void preview()}
    >
      Connect browsers…
    </button>
  </div>
{/if}

<style>
  ul {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    min-height: 28px;
  }
  strong {
    text-transform: capitalize;
  }
  .detail {
    flex: 1;
  }
  .plan {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-top: var(--sp-2);
    border-top: var(--hairline) solid var(--line-hairline);
  }
  .plan strong {
    text-transform: none;
  }
  .steps li {
    display: list-item;
    min-height: 0;
    margin-left: var(--sp-4);
    font-size: var(--fs-xs);
    list-style: disc;
    overflow-wrap: anywhere;
  }
</style>
