<script lang="ts">
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { RoutingRuleDto, SessionPowerAction, SettingsViewDto } from "../../types";
  import PowerActionSelect from "../shell/PowerActionSelect.svelte";
  import AutomationSettings from "./AutomationSettings.svelte";
  import type { SaveSettings } from "./DaemonForm.svelte";
  import QueueSettings from "./QueueSettings.svelte";
  import RulesEditor from "./RulesEditor.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    settings,
    onSave,
    powerAction,
    onPowerAction,
  }: {
    /** Nothing while the daemon has not answered. */
    settings: SettingsViewDto | null;
    onSave: SaveSettings;
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
  } = $props();

  let rules = $state.raw<RoutingRuleDto[] | null>(null);
  const loading = new Task();

  const readRules = async () => {
    rules = await api.listRules();
  };
  void loading.run("Could not load the rules.", readRules);
</script>

<section class="panel" id={anchor("rules")}>
  <h3>Routing rules</h3>
  <TaskMessage task={loading} />
  {#if rules}
    <RulesEditor
      {rules}
      onCreate={async (rule) => {
        await api.createRule(rule);
        await readRules();
      }}
      onUpdate={async (id, rule) => {
        await api.updateRule(id, rule);
        await readRules();
      }}
      onDelete={async (id) => {
        await api.deleteRule(id);
        await readRules();
      }}
      onTest={api.testRoutingRule}
      onPickDirectory={async () => (await api.pickDirectory()).path}
    />
  {/if}
</section>

{#if settings}<QueueSettings {settings} {onSave} />{/if}

<AutomationSettings />

<section class="panel" id={anchor("power")}>
  <h3>When all downloads are done</h3>
  <div class="setting">
    <span class="hint">
      Until Downdeck is closed. There is a countdown first, in which you can cancel it.
    </span>
    <PowerActionSelect value={powerAction} onChange={onPowerAction} />
  </div>
</section>
