<script lang="ts">
  import { HELPERS_NOTE, HelperPick, type Helpers } from "../../helpers.svelte";
  import Dialog from "../Dialog.svelte";
  import HelperChoice from "../HelperChoice.svelte";

  /** Nothing is loaded unless `onAccept` runs. */
  let {
    helpers,
    onAccept,
    onDecline,
  }: { helpers: Helpers; onAccept: (names: string[]) => void; onDecline: () => void } = $props();

  const pick = new HelperPick(() => helpers);
  const uid = $props.id();
</script>

<Dialog
  title="Add free helpers?"
  width={540}
  describedBy={`${uid}-text`}
  closeOnScrim={false}
  onClose={onDecline}
  onSubmit={() => onAccept(pick.names)}
>
  <p class="hint" id={`${uid}-text`}>{HELPERS_NOTE}</p>
  <HelperChoice {pick} />
  {#snippet footer()}
    <button type="button" class="btn" data-autofocus onclick={onDecline}>Not now</button>
    <button type="submit" class="btn primary" disabled={pick.names.length === 0}>{pick.action}</button>
  {/snippet}
</Dialog>
