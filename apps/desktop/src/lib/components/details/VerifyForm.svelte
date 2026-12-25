<script lang="ts">
  import { formatSignature } from "../../checkLabels";
  import type { ChecksumAlgo, VerifyView } from "../../types";

  /** Compares the file with a checksum, and on request with its signature. */
  let {
    onVerify,
    onCopy,
  }: {
    onVerify: (
      algo: ChecksumAlgo,
      expectedHex: string | undefined,
      checkSignature: boolean,
    ) => Promise<VerifyView | null>;
    onCopy: (text: string, label: string) => void;
  } = $props();

  let algo = $state<ChecksumAlgo>("blake3");
  let expected = $state("");
  let withSignature = $state(false);
  let result = $state.raw<VerifyView | null>(null);
  let busy = $state(false);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    try {
      result = await onVerify(algo, expected.trim() || undefined, withSignature);
    } finally {
      busy = false;
    }
  }
</script>

<form onsubmit={submit} aria-label="Verify the file">
  <div class="inline">
    <select aria-label="Checksum algorithm" bind:value={algo}>
      <option value="blake3">BLAKE3</option>
      <option value="sha256">SHA-256</option>
      <option value="sha512">SHA-512</option>
      <option value="md5">MD5</option>
    </select>
    <input
      type="text"
      class="mono"
      aria-label="Expected checksum hex (optional)"
      placeholder="Expected checksum (optional)"
      autocomplete="off"
      spellcheck="false"
      bind:value={expected}
    />
  </div>
  <div class="inline">
    <label class="check">
      <input type="checkbox" bind:checked={withSignature} />
      <span>Check the signature</span>
    </label>
    <button type="submit" class="btn primary small" disabled={busy}>
      {busy ? "Checking…" : "Run check"}
    </button>
  </div>
  {#if result}
    <div class="message" class:ok={result.matched} class:err={!result.matched} role="status">
      <strong>{result.matched ? "Checksum verified" : "Checksum mismatch"}</strong>
      <span class="mono hex">{result.algo.toUpperCase()} {result.computedHex}</span>
      {#if result.signature}<span>Signature: {formatSignature(result.signature)}</span>{/if}
      <button
        type="button"
        class="btn small"
        onclick={() => result && onCopy(result.computedHex, "checksum")}
      >
        Copy
      </button>
    </div>
  {/if}
</form>

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding-bottom: var(--sp-3);
    border-bottom: var(--hairline) solid var(--line-hairline);
  }
  select {
    flex: 0 0 auto;
  }
  .check {
    flex: 1;
  }
  .message {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--sp-1);
  }
  .hex {
    font-size: var(--fs-xs);
    overflow-wrap: anywhere;
  }
</style>
