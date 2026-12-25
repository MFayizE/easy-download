<script lang="ts">
  import { Task } from "../../task.svelte";
  import type { RoutingRuleDto, RuleTestView } from "../../types";

  export interface RuleTestArgs {
    url: string;
    filename?: string;
    candidateRule?: RoutingRuleDto;
  }

  let {
    candidate,
    onTest,
  }: {
    /** The rule in the form, which is tried before the saved ones. */
    candidate: RoutingRuleDto | null;
    onTest: (args: RuleTestArgs) => Promise<RuleTestView>;
  } = $props();

  let url = $state("");
  let result = $state.raw<RuleTestView | null>(null);
  const task = new Task();

  const test = () =>
    task.run("The link could not be tested.", async () => {
      result = null;
      result = await onTest({ url: url.trim(), ...(candidate && { candidateRule: candidate }) });
    });
</script>

<form
  class="field"
  onsubmit={(e) => {
    e.preventDefault();
    void test();
  }}
>
  <label for="rule-test">Where would this link go?</label>
  <div class="inline">
    <input
      id="rule-test"
      type="url"
      bind:value={url}
      required
      placeholder="https://releases.ubuntu.com/24.04/ubuntu-24.04.iso"
    />
    <button type="submit" class="btn" disabled={task.busy}>Test</button>
  </div>
  {#if task.error || result?.validationError}
    <p class="message err" role="alert">{task.error ?? result?.validationError}</p>
  {:else if result}
    <p class="message" class:ok={result.matched} role="status">
      <strong>{result.matched ? (result.ruleName ?? "The rule in the form") : "No rule"}</strong>:
      <span class="path">{result.resolvedDestDir} / {result.resolvedFilename}</span>
    </p>
  {/if}
</form>

<style>
  .path {
    font-weight: var(--fw-medium);
  }
</style>
