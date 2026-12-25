<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import { conditionsOf, draftOf, emptyDraft, ruleOf, type RuleDraft } from "../../ruleDraft";
  import { Task } from "../../task.svelte";
  import type { RoutingRuleDto, RuleTestView } from "../../types";
  import RuleForm from "./RuleForm.svelte";
  import RuleTester, { type RuleTestArgs } from "./RuleTester.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    rules,
    onCreate,
    onUpdate,
    onDelete,
    onTest,
    onPickDirectory,
  }: {
    rules: readonly RoutingRuleDto[];
    onCreate: (rule: RoutingRuleDto) => Promise<void>;
    onUpdate: (id: string, rule: RoutingRuleDto) => Promise<void>;
    onDelete: (id: string) => Promise<void>;
    onTest: (args: RuleTestArgs) => Promise<RuleTestView>;
    onPickDirectory: () => Promise<string | null>;
  } = $props();

  let draft = $state<RuleDraft | null>(null);
  let deleted = $state.raw<RoutingRuleDto | null>(null);
  const task = new Task();

  const sorted = $derived([...rules].sort((a, b) => a.priority - b.priority));
  const candidate = $derived(
    draft && draft.name.trim() && draft.folder.trim() ? ruleOf(draft, 0) : null,
  );

  async function save() {
    if (!draft) return;
    const { id } = draft;
    const priority =
      sorted.find((rule) => rule.id === id)?.priority ?? (sorted.at(-1)?.priority ?? 0) + 10;
    if (id) await onUpdate(id, ruleOf(draft, priority));
    else await onCreate(ruleOf(draft, priority));
    draft = null;
  }

  const update = (rule: RoutingRuleDto, change: Partial<RoutingRuleDto>) =>
    rule.id ? onUpdate(rule.id, { ...rule, ...change }) : Promise.resolve();

  const move = (index: number, step: -1 | 1) =>
    task.run("Could not move the rule.", async () => {
      const order = [...sorted];
      const [moved] = order.splice(index, 1);
      if (!moved) return;
      order.splice(index + step, 0, moved);
      // New numbers for all, because two rules of an older version can have the same one.
      for (const [i, rule] of order.entries()) {
        const priority = (i + 1) * 10;
        if (rule.priority !== priority) await update(rule, { priority });
      }
    });

  const remove = (rule: RoutingRuleDto) =>
    task.run("Could not delete the rule.", async () => {
      if (!rule.id) return;
      await onDelete(rule.id);
      if (draft?.id === rule.id) draft = null;
      deleted = rule;
    });

  const undo = (rule: RoutingRuleDto) =>
    task.run("Could not bring the rule back.", async () => {
      await onCreate({ ...rule, id: null });
      deleted = null;
    });
</script>

{#if sorted.length === 0}
  <p class="hint">
    A rule puts files into a folder by their type, website or size. Without one, everything goes to
    the default folder.
  </p>
{:else}
  <p class="hint">The first rule that fits decides.</p>
  <ol aria-label="Routing rules">
    {#each sorted as rule, i (rule.id ?? i)}
      <li>
        <input
          type="checkbox"
          role="switch"
          class="switch"
          aria-label={`Use the rule ${rule.name}`}
          checked={rule.enabled}
          disabled={task.busy}
          onchange={() =>
            void task.run("Could not change the rule.", () =>
              update(rule, { enabled: !rule.enabled }),
            )}
        />
        <div class="about" class:off={!rule.enabled}>
          <strong class="ellipsis">{rule.name}</strong>
          <span class="hint ellipsis" title={`${conditionsOf(rule)} → ${rule.targetDir}`}>
            {conditionsOf(rule)} → {rule.targetDir}
          </span>
        </div>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label={`Move ${rule.name} up`}
          disabled={i === 0 || task.busy}
          onclick={() => void move(i, -1)}
        >
          <Icon name="arrow-up" size={16} />
        </button>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label={`Move ${rule.name} down`}
          disabled={i === sorted.length - 1 || task.busy}
          onclick={() => void move(i, 1)}
        >
          <Icon name="arrow-down" size={16} />
        </button>
        <button
          type="button"
          class="btn small"
          aria-label={`Edit ${rule.name}`}
          onclick={() => (draft = draftOf(rule))}
        >
          Edit
        </button>
        <button
          type="button"
          class="btn ghost icon-only small"
          aria-label={`Delete ${rule.name}`}
          disabled={task.busy}
          onclick={() => void remove(rule)}
        >
          <Icon name="trash" size={16} />
        </button>
      </li>
    {/each}
  </ol>
{/if}

<TaskMessage {task} />
{#if deleted}
  {@const rule = deleted}
  <div class="message inline" role="status">
    <span class="grow">Deleted the rule {rule.name}.</span>
    <button type="button" class="btn small" disabled={task.busy} onclick={() => void undo(rule)}>
      Undo
    </button>
  </div>
{/if}

{#if draft}
  {#key draft.id}
    <div class="form">
      <RuleForm bind:draft onSave={save} onCancel={() => (draft = null)} {onPickDirectory} />
    </div>
  {/key}
{:else}
  <button type="button" class="btn add" onclick={() => (draft = emptyDraft())}>
    <Icon name="plus" size={16} />
    <span>Add rule</span>
  </button>
{/if}
{#if sorted.length > 0 || draft}<RuleTester {candidate} {onTest} />{/if}

<style>
  ol {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    gap: var(--sp-1);
    min-height: 46px;
    border-bottom: var(--hairline) solid var(--line-hairline);
    font-size: var(--fs-sm);
  }
  .about {
    display: flex;
    flex: 1;
    flex-direction: column;
    min-width: 0;
    margin: 0 var(--sp-2);
  }
  .about.off {
    opacity: 0.6;
  }
  .about strong {
    font-weight: var(--fw-semibold);
  }
  .form {
    padding: var(--sp-4);
    border-radius: var(--radius-md);
    background: var(--bg-app);
  }
  .add {
    align-self: flex-start;
  }
  .grow {
    flex: 1;
  }
</style>
