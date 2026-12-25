<script lang="ts">
  import type { RuleDraft } from "../../ruleDraft";
  import { Task } from "../../task.svelte";
  import TaskMessage from "./TaskMessage.svelte";

  let {
    draft = $bindable(),
    onSave,
    onCancel,
    onPickDirectory,
  }: {
    draft: RuleDraft;
    onSave: () => Promise<void>;
    onCancel: () => void;
    onPickDirectory: () => Promise<string | null>;
  } = $props();

  const uid = $props.id();
  const task = new Task();
</script>

<form
  class="stack"
  aria-label={draft.id ? "Edit rule" : "New rule"}
  onsubmit={(e) => {
    e.preventDefault();
    void task.run("Could not save the rule.", onSave);
  }}
>
  <div class="grid2">
    <label class="field">
      <span>Name of the rule</span>
      <!-- svelte-ignore a11y_autofocus (the form opens because the user asked for it) -->
      <input type="text" autofocus bind:value={draft.name} required placeholder="Linux ISOs" />
    </label>
    <label class="field">
      <span>Category</span>
      <input type="text" bind:value={draft.category} required placeholder="ISOs" />
    </label>
    <label class="field">
      <span>File extension</span>
      <input type="text" bind:value={draft.extension} placeholder="Any, or iso" />
    </label>
    <label class="field">
      <span>Website</span>
      <input type="text" bind:value={draft.domain} placeholder="Any, or *.ubuntu.com" />
    </label>
  </div>
  <div class="field">
    <label for={`${uid}-folder`}>Save to this folder</label>
    <div class="inline">
      <input
        id={`${uid}-folder`}
        type="text"
        bind:value={draft.folder}
        required
        placeholder="Choose a folder"
      />
      <button
        type="button"
        class="btn"
        onclick={async () => (draft.folder = (await onPickDirectory()) ?? draft.folder)}
      >
        Browse…
      </button>
    </div>
  </div>
  <details class="advanced">
    <summary>More conditions and the file name</summary>
    <div class="grid2">
      <label class="field">
        <span>Smallest size in MB</span>
        <input type="number" min="0" step="any" bind:value={draft.minMb} placeholder="Any" />
      </label>
      <label class="field">
        <span>Largest size in MB</span>
        <input type="number" min="0" step="any" bind:value={draft.maxMb} placeholder="Any" />
      </label>
      <label class="field">
        <span>Content type</span>
        <input type="text" bind:value={draft.mime} placeholder="Any, or video/*" />
      </label>
      <label class="field">
        <span>The link contains <span class="optional">(regular expression)</span></span>
        <input type="text" class="mono" bind:value={draft.urlRegex} placeholder="/releases/" />
      </label>
      <label class="field">
        <span>File name</span>
        <input
          type="text"
          class="mono"
          bind:value={draft.filename}
          aria-describedby={`${uid}-name-hint`}
          placeholder={"{name}.{ext}"}
        />
      </label>
      <label class="field">
        <span>Order of the parts</span>
        <select bind:value={draft.priorityMode}>
          <option value="NormalSegmented">Fastest</option>
          <option value="Sequential">From start to end</option>
          <option value="HeadTailPreview">Start and end first, to preview a video</option>
        </select>
      </label>
    </div>
    <p class="hint" id={`${uid}-name-hint`}>
      The file name can have folders and {"{name}, {ext}, {domain}, {category}, {date}, {year}, {month}, {day}"}.
    </p>
  </details>
  <TaskMessage {task} />
  <div class="actions">
    <button type="button" class="btn" onclick={onCancel}>Cancel</button>
    <button type="submit" class="btn primary" disabled={task.busy}>
      {draft.id ? "Save rule" : "Add rule"}
    </button>
  </div>
</form>
