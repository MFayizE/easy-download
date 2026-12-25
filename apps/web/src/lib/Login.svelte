<script lang="ts">
  import { api } from "./api";
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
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
    <div class="lockup">
      <BrandMark size={64} />
      <h1>Downdeck</h1>
      <p class="subtitle">Sign in to manage the downloads of this server.</p>
    </div>
    {#if banner}
      <p class="message warn" role="status">{banner}</p>
    {/if}
    <!-- Password managers save an entry under this name. It is not sent. -->
    <input type="text" name="username" autocomplete="username" value="Downdeck" readonly hidden />
    <div class="field">
      <label for="api-key">API key</label>
      <input
        id="api-key"
        name="password"
        type="password"
        class="mono"
        bind:value={key}
        autocomplete="current-password"
        spellcheck="false"
        placeholder="ddk_xxxxxxxx_…"
        aria-describedby={error ? "login-error" : undefined}
      />
    </div>
    {#if error}
      <p id="login-error" class="message err" role="alert">{error}</p>
    {/if}
    <button class="btn primary" type="submit" disabled={busy || key.trim() === ""}>
      {busy ? "Signing in…" : "Sign in"}
    </button>
    <p class="hint note"><Icon name="lock" size={16} /> The key is sent once. This page never stores it.</p>
  </form>
</main>

<style>
  .login {
    height: 100%;
    display: grid;
    /* Centred, but never cut off at the top on a low screen. */
    align-items: safe center;
    justify-items: center;
    padding: var(--sp-4);
    background: var(--bg-app);
    overflow-y: auto;
  }
  .card {
    width: min(400px, 100%);
    display: flex;
    flex-direction: column;
    gap: var(--sp-4);
    padding: 28px;
    background: var(--bg-surface);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-dialog);
  }
  .lockup {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
  }
  h1 {
    margin: var(--sp-3) 0 var(--sp-1);
    font-size: 24px;
    font-weight: 800;
    letter-spacing: -0.035em;
    line-height: 30px;
  }
  p {
    margin: 0;
  }
  .subtitle {
    color: var(--text-muted);
    font-size: var(--fs-sm);
  }
  .field input,
  .btn {
    height: 38px;
  }
  .note {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
  }
</style>
