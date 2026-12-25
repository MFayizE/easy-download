<script lang="ts">
  import Icon from "../../brand/Icon.svelte";
  import { MAX_QUEUES, newQueueId, queueRules } from "../../queues";
  import { anchor } from "../../settingsIndex";
  import { Task } from "../../task.svelte";
  import type { QueueDto, SettingsViewDto } from "../../types";
  import type { SaveSettings } from "./DaemonForm.svelte";
  import QueueForm from "./QueueForm.svelte";
  import SavedList from "./SavedList.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let { settings, onSave }: { settings: SettingsViewDto; onSave: SaveSettings } = $props();

  const queues = $derived(settings.queues ?? []);
  /** An empty id stands for a new queue. */
  let draft = $state.raw<QueueDto | null>(null);
  const task = new Task();

  const EMPTY: QueueDto = {
    id: "",
    name: "",
    maxConcurrent: 1,
    maxBps: null,
    startHour: null,
    endHour: null,
    enabled: true,
  };

  const save = (queue: QueueDto) =>
    task.run("Could not save the queue.", async () => {
      const id = queue.id || newQueueId(queue.name, queues);
      const next = { ...queue, id };
      const known = queues.some((q) => q.id === id);
      await onSave({
        queues: known ? queues.map((q) => (q.id === id ? next : q)) : [...queues, next],
      });
      draft = null;
    });

  const remove = ({ id }: QueueDto) =>
    task.run("Could not remove the queue.", async () => {
      await onSave({ queues: queues.filter((q) => q.id !== id) });
      if (draft?.id === id) draft = null;
      return "Removed. Its downloads are in the main queue now.";
    });
</script>

<section class="panel" id={anchor("queues")}>
  <h3>Queues</h3>
  <p class="hint">
    A queue has its own speed limit and hours, for example for large files at night. Choose it when
    you add a download, or with a right click in the list.
  </p>
  <SavedList items={queues} nameOf={(queue) => queue.name} disabled={task.busy} onRemove={remove}>
    {#snippet children(queue)}
      <span class="hint">{queueRules(queue)}</span>
    {/snippet}
    {#snippet extra(queue)}
      <input
        type="checkbox"
        role="switch"
        class="switch"
        aria-label={`Start downloads of ${queue.name}`}
        checked={queue.enabled}
        disabled={task.busy}
        onchange={() => void save({ ...queue, enabled: !queue.enabled })}
      />
      <button
        type="button"
        class="btn small"
        aria-label={`Edit ${queue.name}`}
        onclick={() => (draft = queue)}
      >
        Edit
      </button>
    {/snippet}
  </SavedList>
  <TaskMessage {task} />
  {#if draft}
    {#key draft.id}
      <div class="form">
        <QueueForm
          queue={draft}
          isNew={draft.id === ""}
          busy={task.busy}
          onSave={(queue) => void save(queue)}
          onCancel={() => (draft = null)}
        />
      </div>
    {/key}
  {:else if queues.length < MAX_QUEUES}
    <button type="button" class="btn add" onclick={() => (draft = EMPTY)}>
      <Icon name="plus" size={16} />
      <span>Add queue</span>
    </button>
  {/if}
</section>

<style>
  .form {
    padding: var(--sp-4);
    border-radius: var(--radius-md);
    background: var(--bg-app);
  }
  .add {
    align-self: flex-start;
  }
</style>
