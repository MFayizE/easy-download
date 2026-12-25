<script lang="ts">
  import PasswordInput from "./PasswordInput.svelte";

  /** The choice for a new download that is an archive. */
  let {
    extract,
    password = $bindable(),
    several = false,
    complete = false,
    withPassword,
    onChange,
  }: {
    extract: boolean;
    password: string;
    several?: boolean;
    /** The file is already here. */
    complete?: boolean;
    /** The archive is of a kind that can have a password. */
    withPassword: boolean;
    onChange: (extract: boolean) => void;
  } = $props();

  const uid = $props.id();
</script>

<div class="choice" role="group" aria-label="Archive">
  <label class="check">
    <input
      type="checkbox"
      checked={extract}
      aria-describedby={`${uid}-hint`}
      onchange={(e) => onChange(e.currentTarget.checked)}
    />
    <span>{complete ? "Extract" : "Extract when done"}</span>
  </label>
  {#if extract && withPassword}
    <div class="password">
      <PasswordInput
        bind:value={password}
        label={several ? "Password of the archives" : "Password of the archive"}
        placeholder="Password, if it has one"
      />
    </div>
  {/if}
  <span class="hint" id={`${uid}-hint`}>
    {several ? "Each archive gets a folder of its own beside it." : "Into a new folder beside the file."}
  </span>
</div>

<style>
  .choice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px var(--sp-3);
    min-height: 54px;
  }
  .password {
    flex: 1;
    min-width: 200px;
  }
  .hint {
    flex-basis: 100%;
  }
</style>
