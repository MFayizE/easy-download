<script lang="ts">
  import { api } from "./api";
  import BrandMark from "./brand/BrandMark.svelte";
  import Icon from "./brand/Icon.svelte";
  import { explainLoginError as explain } from "./explain";
  import type { Scope } from "./types";

  let {
    onSignedIn,
    banner = null,
  }: { onSignedIn: (s: Scope) => void; banner?: string | null } = $props();

  let key = $state("");
  let busy = $state(false);
  let error = $state<string | null>(null);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (busy) return;
    if (key.trim() === "") {
      error = "Enter your API key first.";
      return;
    }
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

<main>
  <form onsubmit={submit} novalidate>
    <div><BrandMark wordmark size={34} /></div>
    <div>
      <h1>Sign in</h1>
      <p class="about">to the downloads of <strong>{location.host}</strong></p>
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
        bind:value={key}
        autocomplete="current-password"
        spellcheck="false"
        placeholder="ddk_…"
        aria-invalid={error !== null}
        aria-describedby={error ? "login-error" : "login-hint"}
      />
      <span id="login-hint" class="hint">Make one on the server: <code>downdeck-daemon remote-key create</code></span>
    </div>
    {#if error}
      <p id="login-error" class="message err" role="alert">{error}</p>
    {/if}
    <button class="btn primary" type="submit" disabled={busy}>{busy ? "Signing in…" : "Sign in"}</button>
  </form>
  <footer>
    <Icon name="lock" size={16} />
    <span>The key is sent once. This page never stores it.</span>
  </footer>
</main>

<style>
  main {
    display: flex;
    flex-direction: column;
    height: 100%;
    background: var(--bg-surface);
    overflow-y: auto;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--sp-5);
    width: min(340px, 100% - 2 * var(--sp-4));
    margin: auto;
    padding: var(--sp-5) 0;
  }
  h1 {
    margin: 0;
    font-size: var(--fs-xl);
    font-weight: var(--fw-bold);
    letter-spacing: -0.015em;
    line-height: 28px;
  }
  .about {
    margin: 0;
    color: var(--text-secondary);
    overflow-wrap: anywhere;
  }
  .about strong {
    font-weight: var(--fw-semibold);
  }
  form :is(.field input, .btn) {
    height: 38px;
  }
  code {
    display: block;
    font-family: var(--font-mono);
    font-size: 11px;
  }
  footer {
    display: flex;
    flex: none;
    align-items: center;
    justify-content: center;
    gap: var(--sp-2);
    min-height: var(--deck-h);
    padding: 0 var(--sp-4);
    background: var(--deck-bg);
    color: var(--deck-muted);
    font-size: var(--fs-sm);
  }
</style>
