<script lang="ts">
  import { api } from "./api";
  import BrandMark from "./brand/BrandMark.svelte";
  import { explainLoginError as explain } from "./explain";
  import type { Scope } from "./types";

  let { onSignedIn, banner = null }: { onSignedIn: (s: Scope) => void; banner?: string | null } = $props();

  let key = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (busy || key.trim() === "") return;
    busy = true;
    error = null;
    try {
      const res = await api.login(key.trim());
      key = "";
      onSignedIn(res.scope);
    } catch (err) {
      error = explain(err);
    } finally {
      busy = false;
    }
  }
</script>

<main class="login">
  <form class="card" onsubmit={submit}>
    <h1><BrandMark wordmark size={36} /></h1>
    <p class="muted">Sign in with a remote API key. It is sent once and never stored by this page.</p>
    {#if banner}
      <p class="banner" role="status">{banner}</p>
    {/if}
    <!-- Password managers save an entry under this name. It is not sent. -->
    <input type="text" name="username" autocomplete="username" value="Downdeck" readonly hidden />
    <label for="api-key">API key</label>
    <input
      id="api-key"
      name="password"
      type="password"
      bind:value={key}
      autocomplete="current-password"
      spellcheck="false"
      placeholder="ddk_xxxxxxxx_…"
      aria-describedby={error ? "login-error" : undefined}
    />
    {#if error}
      <p id="login-error" class="error" role="alert">{error}</p>
    {/if}
    <button class="btn primary" type="submit" disabled={busy || key.trim() === ""}>
      {busy ? "Signing in…" : "Sign in"}
    </button>
  </form>
</main>

<style>
  .login {
    height: 100%;
    display: grid;
    place-items: center;
    padding: var(--sp-4);
  }
  .card {
    width: min(420px, 100%);
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-5);
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-md);
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-semibold);
  }
  p {
    margin: 0;
  }
  label {
    margin-top: var(--sp-2);
    font-weight: var(--fw-medium);
  }
  input {
    width: 100%;
    height: 32px;
  }
  .error {
    color: var(--status-danger);
  }
  .banner {
    color: var(--status-warning);
  }
  .btn {
    margin-top: var(--sp-2);
    justify-content: center;
    height: 32px;
  }
</style>
