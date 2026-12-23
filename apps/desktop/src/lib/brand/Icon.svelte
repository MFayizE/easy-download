<script lang="ts">
  import { ICONS, type IconName } from "./icons";

  /** 20 px is the default. 16 px is for dense rows and needs a heavier stroke to stay legible. */
  let { name, size = 20 }: { name: IconName; size?: 16 | 20 } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width={size === 16 ? 2.25 : 1.75}
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  class="icon"
>
  <path d={ICONS[name]} />
</svg>

<style>
  .icon {
    flex-shrink: 0;
    display: inline-block;
    vertical-align: middle;
  }
</style>
