<script lang="ts">
  import Icon from "../brand/Icon.svelte";
  import type { CommandError, RoutingRuleDto, RuleTestView } from "../types";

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
    onTest: (args: {
      url: string;
      mime?: string;
      filename?: string;
      sizeBytes?: number;
      candidateRule?: RoutingRuleDto;
    }) => Promise<RuleTestView>;
    onPickDirectory: () => Promise<string | null>;
  } = $props();

  let editingId = $state<string | null>(null);
  let name = $state("");
  let matchDomainGlob = $state("");
  let matchMimeGlob = $state("");
  let matchExtGlob = $state("");
  let matchUrlRegex = $state("");
  let minSizeBytes = $state("");
  let maxSizeBytes = $state("");
  let targetDir = $state("");
  let filenameTemplate = $state("{name}.{ext}");
  let category = $state("General");
  let priorityMode = $state<"NormalSegmented" | "Sequential" | "HeadTailPreview">("NormalSegmented");
  let enabled = $state(true);
  let formError = $state<string | null>(null);
  let saving = $state(false);

  let testUrl = $state("https://releases.ubuntu.com/24.04/ubuntu-24.04.iso");
  let testMime = $state("");
  let testFilename = $state("");
  let testResult = $state<RuleTestView | null>(null);
  let testing = $state(false);

  let sortedRules = $derived([...rules].sort((a, b) => a.priority - b.priority));

  function clearForm() {
    editingId = null;
    name = "";
    matchDomainGlob = "";
    matchMimeGlob = "";
    matchExtGlob = "";
    matchUrlRegex = "";
    minSizeBytes = "";
    maxSizeBytes = "";
    targetDir = "";
    filenameTemplate = "{name}.{ext}";
    category = "General";
    priorityMode = "NormalSegmented";
    enabled = true;
    formError = null;
  }

  function loadForEdit(r: RoutingRuleDto) {
    editingId = r.id;
    name = r.name;
    matchDomainGlob = r.matchDomainGlob ?? "";
    matchMimeGlob = r.matchMimeGlob ?? "";
    matchExtGlob = r.matchExtGlob ?? "";
    matchUrlRegex = r.matchUrlRegex ?? "";
    minSizeBytes = r.minSizeBytes !== null ? String(r.minSizeBytes) : "";
    maxSizeBytes = r.maxSizeBytes !== null ? String(r.maxSizeBytes) : "";
    targetDir = r.targetDir;
    filenameTemplate = r.filenameTemplate;
    category = r.category;
    priorityMode = r.priorityMode;
    enabled = r.enabled;
    formError = null;
  }

  function buildDraft(priority: number): RoutingRuleDto {
    const minVal = minSizeBytes.trim() ? Number.parseInt(minSizeBytes.trim(), 10) : null;
    const maxVal = maxSizeBytes.trim() ? Number.parseInt(maxSizeBytes.trim(), 10) : null;
    return {
      id: editingId,
      priority,
      enabled,
      name: name.trim(),
      matchDomainGlob: matchDomainGlob.trim() || null,
      matchMimeGlob: matchMimeGlob.trim() || null,
      matchExtGlob: matchExtGlob.trim() || null,
      matchUrlRegex: matchUrlRegex.trim() || null,
      minSizeBytes: minVal !== null && Number.isFinite(minVal) ? minVal : null,
      maxSizeBytes: maxVal !== null && Number.isFinite(maxVal) ? maxVal : null,
      targetDir: targetDir.trim(),
      filenameTemplate: filenameTemplate.trim() || "{name}.{ext}",
      category: category.trim() || "General",
      priorityMode,
    };
  }

  async function saveRule(e: SubmitEvent) {
    e.preventDefault();
    formError = null;
    saving = true;
    try {
      const existing = sortedRules.find((r) => r.id === editingId);
      const priority = existing
        ? existing.priority
        : (sortedRules[sortedRules.length - 1]?.priority ?? 0) + 10;
      const draft = buildDraft(priority);
      if (editingId) {
        await onUpdate(editingId, draft);
      } else {
        await onCreate(draft);
      }
      clearForm();
    } catch (err) {
      formError = (err as CommandError)?.message ?? "Could not save routing rule.";
    } finally {
      saving = false;
    }
  }

  async function moveRule(index: number, delta: -1 | 1) {
    const targetIdx = index + delta;
    if (targetIdx < 0 || targetIdx >= sortedRules.length) return;
    const reordered = [...sortedRules];
    const a = reordered[index];
    const b = reordered[targetIdx];
    if (!a?.id || !b?.id) return;
    if (a.priority === b.priority) {
      reordered[index] = b;
      reordered[targetIdx] = a;
      for (let i = 0; i < reordered.length; i += 1) {
        const item = reordered[i];
        if (item?.id) await onUpdate(item.id, { ...item, priority: (i + 1) * 10 });
      }
      return;
    }
    await onUpdate(a.id, { ...a, priority: b.priority });
    await onUpdate(b.id, { ...b, priority: a.priority });
  }

  async function toggleRule(r: RoutingRuleDto) {
    if (!r.id) return;
    await onUpdate(r.id, { ...r, enabled: !r.enabled });
  }

  async function runDryTest() {
    if (!testUrl.trim()) return;
    testing = true;
    formError = null;
    try {
      const args: {
        url: string;
        mime?: string;
        filename?: string;
        candidateRule?: RoutingRuleDto;
      } = { url: testUrl.trim() };
      if (testMime.trim()) args.mime = testMime.trim();
      if (testFilename.trim()) args.filename = testFilename.trim();
      if (name.trim() && targetDir.trim()) {
        args.candidateRule = buildDraft(0);
      }
      testResult = await onTest(args);
    } catch (err) {
      formError = (err as CommandError)?.message ?? "Dry-run test failed.";
    } finally {
      testing = false;
    }
  }

  async function browseDir() {
    const picked = await onPickDirectory();
    if (picked) targetDir = picked;
  }
</script>

<div class="rules-root">
  <div class="rule-list-wrap">
    {#if sortedRules.length === 0}
      <div class="muted">No routing rules yet. Downloads go to your default folder.</div>
    {:else}
      <table class="rules-table" aria-label="Smart routing rules">
        <thead>
          <tr>
            <th>#</th>
            <th>Name</th>
            <th>Match</th>
            <th>Category</th>
            <th>Actions</th>
          </tr>
        </thead>
        <tbody>
          {#each sortedRules as r, idx (r.id ?? idx)}
            <tr class:disabled={!r.enabled}>
              <td class="num">{idx + 1}</td>
              <td>{r.name}</td>
              <td class="mono match-cell">
                {[r.matchDomainGlob, r.matchExtGlob && `*.${r.matchExtGlob}`, r.matchMimeGlob, r.matchUrlRegex]
                  .filter(Boolean)
                  .join(" · ") || "any"}
              </td>
              <td>{r.category}</td>
              <td class="row-actions">
                <button
                  type="button"
                  class="mini"
                  aria-label={`Move ${r.name} up`}
                  disabled={idx === 0}
                  onclick={() => void moveRule(idx, -1)}
                ><Icon name="arrow-up" size={16} /></button>
                <button
                  type="button"
                  class="mini"
                  aria-label={`Move ${r.name} down`}
                  disabled={idx === sortedRules.length - 1}
                  onclick={() => void moveRule(idx, 1)}
                ><Icon name="arrow-down" size={16} /></button>
                <button
                  type="button"
                  class="mini"
                  aria-label={`Toggle ${r.name}`}
                  onclick={() => void toggleRule(r)}
                >{r.enabled ? "On" : "Off"}</button>
                <button type="button" class="mini" onclick={() => loadForEdit(r)}>Edit</button>
                <button
                  type="button"
                  class="mini danger"
                  aria-label={`Delete ${r.name}`}
                  onclick={() => {
                    if (r.id) void onDelete(r.id);
                  }}
                >Del</button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
  </div>

  <form class="rule-form" onsubmit={saveRule}>
    <div class="form-head">
      <strong>{editingId ? "Edit Rule" : "New Routing Rule"}</strong>
      {#if editingId}
        <button type="button" class="mini" onclick={clearForm}>Cancel edit</button>
      {/if}
    </div>

    <div class="grid2">
      <label class="field">
        <span>Rule name</span>
        <input type="text" bind:value={name} required placeholder="Linux ISOs" />
      </label>
      <label class="field">
        <span>Category</span>
        <input type="text" bind:value={category} required placeholder="ISOs" />
      </label>
      <label class="field">
        <span>Domain glob</span>
        <input type="text" bind:value={matchDomainGlob} placeholder="*.ubuntu.com" />
      </label>
      <label class="field">
        <span>Extension glob</span>
        <input type="text" bind:value={matchExtGlob} placeholder="iso" />
      </label>
      <label class="field">
        <span>MIME glob</span>
        <input type="text" bind:value={matchMimeGlob} placeholder="video/*" />
      </label>
      <label class="field">
        <span>URL regex (linear, ≤ 512 B)</span>
        <input type="text" bind:value={matchUrlRegex} placeholder="/releases/" class="mono" />
      </label>
      <label class="field">
        <span>Min size (bytes)</span>
        <input type="number" min="0" bind:value={minSizeBytes} />
      </label>
      <label class="field">
        <span>Max size (bytes)</span>
        <input type="number" min="0" bind:value={maxSizeBytes} />
      </label>
    </div>

    <div class="field">
      <span>Destination directory</span>
      <div class="inline">
        <input type="text" bind:value={targetDir} required placeholder="Select folder…" />
        <button type="button" class="btn secondary" onclick={browseDir}>Browse…</button>
      </div>
    </div>

    <div class="grid2">
      <label class="field">
        <span>Filename template</span>
        <input
          type="text"
          bind:value={filenameTemplate}
          class="mono"
          placeholder="{'{domain}'}/{'{name}'}.{'{ext}'}"
        />
      </label>
      <label class="field">
        <span>Priority mode</span>
        <select bind:value={priorityMode}>
          <option value="NormalSegmented">Normal segmented</option>
          <option value="Sequential">Sequential</option>
          <option value="HeadTailPreview">Head/Tail preview</option>
        </select>
      </label>
    </div>

    <label class="check">
      <input type="checkbox" bind:checked={enabled} />
      <span>Enabled</span>
    </label>

    {#if formError}
      <div class="status err" role="alert">{formError}</div>
    {/if}

    <div class="actions">
      <button type="submit" class="btn primary" disabled={saving || !name.trim() || !targetDir.trim()}>
        {editingId ? "Update rule" : "Add rule"}
      </button>
    </div>
  </form>

  <div class="dry-run">
    <div class="form-head"><strong>Live Dry-Run Tester</strong></div>
    <div class="grid2">
      <label class="field">
        <span>Test URL</span>
        <input type="url" bind:value={testUrl} placeholder="https://..." />
      </label>
      <label class="field">
        <span>Test filename (optional)</span>
        <input type="text" bind:value={testFilename} placeholder="ubuntu-24.04.iso" />
      </label>
    </div>
    <div class="inline">
      <input type="text" bind:value={testMime} placeholder="MIME (optional, e.g. video/mp4)" class="mime-in" />
      <button type="button" class="btn secondary" disabled={testing || !testUrl.trim()} onclick={runDryTest}>
        {testing ? "Testing…" : "Test rule"}
      </button>
    </div>

    {#if testResult}
      <div class="status" class:err={Boolean(testResult.validationError)} class:ok={!testResult.validationError && testResult.matched} role="status">
        {#if testResult.validationError}
          Validation error: {testResult.validationError}
        {:else}
          <strong>{testResult.matched ? `Matched: ${testResult.ruleName ?? testResult.ruleId}` : "No rule matched (default)"}</strong>
          · Category: <code>{testResult.category}</code>
          · Path: <code class="mono">{testResult.resolvedDestDir} / {testResult.resolvedFilename}</code>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .rules-root {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    font-size: var(--fs-xs);
  }
  .rules-table {
    width: 100%;
    border-collapse: collapse;
    border: var(--hairline) solid var(--line-hairline);
  }
  .rules-table th,
  .rules-table td {
    padding: 4px 6px;
    border-bottom: var(--hairline) solid var(--line-hairline);
    text-align: left;
  }
  .rules-table th {
    background: var(--bg-subtle);
    color: var(--text-secondary);
    font-weight: var(--fw-semibold);
  }
  .rules-table tr.disabled {
    opacity: 0.6;
  }
  .match-cell {
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row-actions {
    display: flex;
    gap: 3px;
    white-space: nowrap;
  }
  .rule-form,
  .dry-run {
    padding: var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }
  .form-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-2);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    color: var(--text-secondary);
  }
  .field input,
  .field select,
  .mime-in {
    height: 26px;
    padding: 0 6px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-xs);
  }
  .inline {
    display: flex;
    gap: var(--sp-2);
  }
  .inline input {
    flex: 1;
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
  }
  .status {
    padding: 6px 8px;
    border-radius: var(--radius-sm);
    border: var(--hairline) solid var(--line-hairline);
    background: var(--bg-surface);
  }
  .status.ok {
    color: var(--status-success);
  }
  .status.err {
    color: var(--status-danger);
  }
  .btn {
    height: 26px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: var(--hairline) solid transparent;
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .btn.primary {
    background: var(--accent);
    color: var(--on-accent);
  }
  .btn.secondary {
    background: var(--bg-subtle);
    border-color: var(--line-strong);
    color: var(--text-primary);
  }
  .mini {
    padding: 2px 5px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    color: var(--text-primary);
    font-size: 11px;
    cursor: pointer;
  }
  .mini.danger {
    color: var(--status-danger);
  }
  .muted {
    color: var(--text-muted);
  }
  .mono {
    font-family: var(--font-mono);
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
</style>
