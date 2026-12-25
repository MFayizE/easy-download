<script lang="ts">
  import { untrack } from "svelte";
  import { Task } from "../../task.svelte";
  import type { ScheduleConfigDto, ScheduleSlot } from "../../types";
  import SettingsForm from "./SettingsForm.svelte";

  let {
    schedule,
    onSave,
  }: {
    schedule: ScheduleConfigDto;
    onSave: (next: ScheduleConfigDto) => Promise<void>;
  } = $props();

  const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
  const HOURS = Array.from({ length: 24 }, (_, i) => i);
  const SLOTS = DAYS.length * HOURS.length;
  const NO_LIMIT: ScheduleSlot = { mode: "unlimited" };
  const cap = (mb: number): ScheduleSlot => ({ mode: "cap_bps", bps: mb * 1_000_000 });

  /** What an hour can be painted with. */
  const PAINTS = [
    { label: "No limit", slot: NO_LIMIT },
    { label: "5 MB/s", slot: cap(5) },
    { label: "2 MB/s", slot: cap(2) },
    { label: "Paused", slot: { mode: "paused" } },
  ] as const satisfies readonly { label: string; slot: ScheduleSlot }[];

  const week = (at: (day: number, hour: number) => ScheduleSlot) =>
    DAYS.flatMap((_, day) => HOURS.map((hour) => at(day, hour)));
  const PLANS = [
    {
      label: "Slower in working hours",
      slots: week((day, hour) => (day < 5 && hour >= 9 && hour < 18 ? cap(2) : NO_LIMIT)),
    },
    { label: "Full speed at night only", slots: week((_, hour) => (hour < 7 ? NO_LIMIT : cap(5))) },
    { label: "Clear", slots: week(() => NO_LIMIT) },
  ];

  const first = untrack(() => schedule);
  let enabled = $state(first.enabled);
  let slots = $state.raw<ScheduleSlot[]>(
    first.slots.length === SLOTS ? first.slots : week(() => NO_LIMIT),
  );
  let adaptive = $state({ ...first.adaptive });
  let floorKib = $state(Math.max(64, Math.round(first.adaptive.minFloorBps / 1024)));

  let paint = $state(2);
  let painting = $state(false);
  /** Only one hour is a stop of the Tab key. The arrow keys go to the others. */
  let current = $state(0);
  const task = new Task();

  const edited = $derived<ScheduleConfigDto>({
    enabled,
    slots,
    adaptive: { ...adaptive, minFloorBps: floorKib * 1024 },
  });
  let saved = $state(untrack(() => JSON.stringify(edited)));

  function paintHour(at: number) {
    current = at;
    const { slot } = PAINTS[paint] ?? PAINTS[0];
    slots = slots.map((old, i) => (i === at ? slot : old));
    // Who paints a schedule wants it to work.
    enabled = true;
  }

  const speed = (slot: ScheduleSlot) =>
    slot.mode === "cap_bps" ? `${slot.bps / 1_000_000} MB/s` : slot.mode === "paused" ? "Paused" : "No limit";
  const look = (slot: ScheduleSlot) =>
    slot.mode === "cap_bps" ? (slot.bps <= 2_000_000 ? "slow" : "capped") : slot.mode;

  function onkeydown(e: KeyboardEvent) {
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      paintHour(current);
      return;
    }
    const step = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: 24, ArrowUp: -24 }[e.key];
    const next = current + (step ?? 0);
    if (!step || next < 0 || next >= SLOTS) return;
    e.preventDefault();
    current = next;
    (e.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(".hour")[next]?.focus();
  }

  const save = () =>
    task.run("Could not save the schedule.", async () => {
      await onSave($state.snapshot(edited) as ScheduleConfigDto);
      saved = JSON.stringify(edited);
      return "Schedule saved.";
    });
</script>

<svelte:window onpointerup={() => (painting = false)} />

<SettingsForm
  {task}
  changed={JSON.stringify(edited) !== saved}
  save="Save schedule"
  onSave={() => void save()}
>
  <label class="check">
    <input type="checkbox" bind:checked={enabled} />
    <span>Use a speed limit for each hour of the week</span>
  </label>

  <div class="tools">
    <div class="segmented" role="group" aria-label="Paint with">
      {#each PAINTS as { label, slot }, i (label)}
        <button type="button" aria-pressed={paint === i} onclick={() => (paint = i)}>
          <i class={`mark ${look(slot)}`}></i>{label}
        </button>
      {/each}
    </div>
    <div class="plans">
      {#each PLANS as plan (plan.label)}
        <button
          type="button"
          class="btn ghost small"
          onclick={() => {
            slots = plan.slots;
            enabled = plan.label !== "Clear";
          }}
        >
          {plan.label}
        </button>
      {/each}
    </div>
  </div>

  <!-- svelte-ignore a11y_no_noninteractive_element_interactions (the keys belong to the hours) -->
  <div class="week" class:off={!enabled} role="group" aria-label="Weekly speed limits" {onkeydown}>
    {#each DAYS as day, d (day)}
      <span class="day">{day}</span>
      {#each HOURS as hour (hour)}
        {@const at = d * 24 + hour}
        {@const slot = slots[at] ?? NO_LIMIT}
        <button
          type="button"
          class={`hour ${look(slot)}`}
          tabindex={at === current ? 0 : -1}
          aria-label={`${day} ${hour}:00, ${speed(slot)}`}
          title={`${day} ${hour}:00, ${speed(slot)}`}
          onpointerdown={() => {
            painting = true;
            paintHour(at);
          }}
          onpointerenter={() => {
            if (painting) paintHour(at);
          }}
        ></button>
      {/each}
    {/each}
    <span></span>
    {#each [0, 6, 12, 18] as hour (hour)}<span class="scale num">{hour}:00</span>{/each}
  </div>
  <p class="hint">Choose a speed, then drag over the hours. The times are those of this computer.</p>

  <details class="advanced">
    <summary>Make room for others</summary>
    <div class="stack">
      <label class="check">
        <input type="checkbox" bind:checked={adaptive.enabled} />
        <span>Go slower while downloads make the connection slow to respond</span>
      </label>
      <p class="hint">
        Measured on the running downloads only, so nothing is sent for it when none runs.
      </p>
      {#if adaptive.enabled}
        <div class="grid2">
          <label class="field">
            <span>Response time may rise by <span class="optional">20 to 500 ms</span></span>
            <input type="number" min="20" max="500" required bind:value={adaptive.spikeThresholdMs} />
          </label>
          <label class="field">
            <span>Never slower than <span class="optional">KiB/s, from 64</span></span>
            <input type="number" min="64" step="any" required bind:value={floorKib} />
          </label>
        </div>
      {/if}
    </div>
  </details>
</SettingsForm>

<style>
  .tools,
  .plans {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1);
  }
  .tools {
    justify-content: space-between;
  }
  .week {
    display: grid;
    grid-template-columns: 34px repeat(24, minmax(10px, 1fr));
    gap: 2px;
    align-items: center;
    touch-action: none;
    user-select: none;
  }
  .week.off {
    opacity: 0.55;
  }
  .day,
  .scale {
    color: var(--text-muted);
    font-size: var(--fs-xs);
  }
  .scale {
    grid-column: span 6;
    text-align: left;
  }
  .hour {
    height: 18px;
    padding: 0;
    border: 0;
    border-radius: 2px;
    cursor: pointer;
  }
  i {
    width: 10px;
    height: 10px;
    border-radius: 2px;
  }
  i.capped {
    box-shadow: inset 0 -5px 0 var(--accent);
  }
  /* The slower, the fuller. A pause is an empty box, so that it is not told by its colour alone. */
  .unlimited {
    background: var(--bg-selected);
  }
  .capped {
    background: var(--bg-selected);
    box-shadow: inset 0 -8px 0 var(--accent);
  }
  .slow {
    background: var(--accent);
  }
  .paused {
    background: var(--bg-surface);
    box-shadow: inset 0 0 0 2px var(--text-muted);
  }
  @media (forced-colors: active) {
    .hour,
    i {
      border: 1px solid CanvasText;
      forced-color-adjust: none;
    }
  }
</style>
