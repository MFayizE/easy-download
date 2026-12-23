<script lang="ts">
  import { api } from "../../ipc";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { RoutingRuleDto, SessionPowerAction } from "../../types";
  import AutomationTab from "../AutomationTab.svelte";
  import PowerActionSelect from "../PowerActionSelect.svelte";
  import RulesEditor from "../RulesEditor.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    powerAction,
    onPowerAction,
  }: {
    powerAction: SessionPowerAction;
    onPowerAction: (action: SessionPowerAction) => void;
  } = $props();

  let rules = $state.raw<RoutingRuleDto[]>([]);
  const loading = new Task();

  const readRules = async () => {
    rules = await api.listRules();
  };
  void loading.run("Could not load the rules.", readRules);
</script>

<section class="panel" id={anchor("rules")}>
  <h3>Routing rules</h3>
  <TaskMessage task={loading} />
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
</section>

<AutomationTab />

<section class="panel" id={anchor("power")}>
  <h3>When the queue is done</h3>
  <div class="inline">
    <PowerActionSelect value={powerAction} onChange={onPowerAction} />
  </div>
  <p class="hint">
    For this session only. A countdown lets you cancel first. The status bar has the same
    choice.
  </p>
</section>
