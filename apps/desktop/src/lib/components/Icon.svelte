<script lang="ts">
  export type IconName =
    | "plus"
    | "play"
    | "pause"
    | "pause-circle"
    | "search"
    | "sun"
    | "moon"
    | "sidebar"
    | "check"
    | "clock"
    | "alert"
    | "refresh"
    | "x"
    | "trash"
    | "copy"
    | "folder"
    | "chevron-up"
    | "chevron-down"
    | "layers"
    | "download"
    | "ban"
    | "command"
    | "shield"
    | "external"
    | "pin"
    | "settings";

  let { name, size = 16 }: { name: IconName; size?: number } = $props();
</script>

<svg
  width={size}
  height={size}
  viewBox="0 0 16 16"
  fill="none"
  stroke="currentColor"
  stroke-width="1.5"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
  class="icon"
>
  {#if name === "plus"}
    <path d="M8 3v10M3 8h10" />
  {:else if name === "play"}
    <path d="M4.5 3l8 5-8 5V3z" />
  {:else if name === "pause"}
    <path d="M5.5 3v10M10.5 3v10" />
  {:else if name === "pause-circle"}
    <circle cx="8" cy="8" r="6" />
    <path d="M6.5 5.8v4.4M9.5 5.8v4.4" />
  {:else if name === "search"}
    <circle cx="7" cy="7" r="4.5" />
    <path d="M10.5 10.5L13.5 13.5" />
  {:else if name === "sun"}
    <circle cx="8" cy="8" r="3" />
    <path d="M8 1.5v1.5M8 13v1.5M1.5 8H3M13 8h1.5M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M12.6 3.4l-1.1 1.1M4.5 11.5l-1.1 1.1" />
  {:else if name === "moon"}
    <path d="M12.8 9.8A5.2 5.2 0 1 1 6.2 3.2a4.1 4.1 0 0 0 6.6 6.6z" />
  {:else if name === "sidebar"}
    <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
    <path d="M5.8 2.5v11" />
  {:else if name === "check"}
    <path d="M3 8.5l3.2 3.2L13 4.8" />
  {:else if name === "clock"}
    <circle cx="8" cy="8" r="6" />
    <path d="M8 4.8V8l2.2 1.5" />
  {:else if name === "alert"}
    <path d="M8 2.2l6.2 11H1.8L8 2.2z" />
    <path d="M8 6.4v3.4M8 11.6h.01" />
  {:else if name === "refresh"}
    <path d="M13 7a5 5 0 1 0-1.1 3.7" />
    <path d="M13 3.5V7H9.5" />
  {:else if name === "x"}
    <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" />
  {:else if name === "trash"}
    <path d="M2.5 4h11M6 4V2.5h4V4M4.5 4l.6 9.5h5.8l.6-9.5" />
  {:else if name === "copy"}
    <rect x="5.5" y="5.5" width="8" height="8" rx="1" />
    <path d="M10.5 5.5V3a1 1 0 0 0-1-1H3a1 1 0 0 0-1 1v6.5a1 1 0 0 0 1 1h2.5" />
  {:else if name === "folder"}
    <path d="M2 4a1 1 0 0 1 1-1h3l1.5 2H13a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H3a1 1 0 0 1-1-1V4z" />
  {:else if name === "chevron-up"}
    <path d="M4 10l4-4 4 4" />
  {:else if name === "chevron-down"}
    <path d="M4 6l4 4 4-4" />
  {:else if name === "layers"}
    <path d="M8 2L2 5.2 8 8.4l6-3.2L8 2z" />
    <path d="M2 8.2L8 11.4l6-3.2M2 11.2L8 14.4l6-3.2" />
  {:else if name === "download"}
    <path d="M8 2.5v8M4.8 7.5L8 10.7l3.2-3.2M2.5 13h11" />
  {:else if name === "ban"}
    <circle cx="8" cy="8" r="6" />
    <path d="M3.8 12.2l8.4-8.4" />
  {:else if name === "command"}
    <rect x="2.5" y="2.5" width="3" height="3" rx="0.8" />
    <rect x="10.5" y="2.5" width="3" height="3" rx="0.8" />
    <rect x="2.5" y="10.5" width="3" height="3" rx="0.8" />
    <rect x="10.5" y="10.5" width="3" height="3" rx="0.8" />
    <path d="M5.5 5.5h5v5h-5z" />
  {:else if name === "shield"}
    <path d="M8 2L3 4v4c0 3.2 2.2 5.4 5 6 2.8-.6 5-2.8 5-6V4L8 2z" />
  {:else if name === "external"}
    <path d="M6.5 3.5H3.5v9h9v-3M9 3.5h3.5V7M7.5 8.5l5-5" />
  {:else if name === "pin"}
    <path d="M9.5 2.5l4 4-2.5 1-2.5 2.5.5 2.5L6.5 10 3 13.5 6 10 3.5 7.5 6 8l2.5-2.5 1-3z" />
  {:else if name === "settings"}
    <circle cx="8" cy="8" r="2.2" />
    <path d="M8 1.8v1.6M8 12.6v1.6M1.8 8h1.6M12.6 8h1.6M3.6 3.6l1.1 1.1M11.3 11.3l1.1 1.1M12.4 3.6l-1.1 1.1M4.7 11.3l-1.1 1.1" />
  {/if}
</svg>

<style>
  .icon {
    flex-shrink: 0;
    display: inline-block;
    vertical-align: middle;
  }
</style>
