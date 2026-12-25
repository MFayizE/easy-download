<script lang="ts">
  import { encodeQrMatrix } from "../../qrSvg";

  let { text, label }: { text: string; label: string } = $props();

  const QUIET = 4;
  const code = $derived(encodeQrMatrix(text));
  const path = $derived(
    code?.modules
      .flatMap((row, y) => row.map((dark, x) => (dark ? `M${x + QUIET} ${y + QUIET}h1v1h-1z` : "")))
      .join(""),
  );
</script>

{#if code}
  <!-- Always dark on white: many cameras do not read it the other way round. -->
  <svg
    role="img"
    aria-label={label}
    viewBox={`0 0 ${code.size + QUIET * 2} ${code.size + QUIET * 2}`}
    shape-rendering="crispEdges"
  >
    <rect width="100%" height="100%" fill="#ffffff" />
    <path d={path} fill="#0b1220" />
  </svg>
{:else}
  <p class="hint">This address is too long for a QR code.</p>
{/if}

<style>
  svg {
    width: 156px;
    height: 156px;
    border-radius: var(--radius-md);
  }
</style>
