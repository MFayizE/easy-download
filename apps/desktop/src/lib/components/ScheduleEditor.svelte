<script lang="ts">
  import type { ScheduleConfigDto, ScheduleSlot } from "../types";

  const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
  const HOURS = Array.from({ length: 24 }, (_, i) => i);

  let {
    schedule,
    onSave,
  }: {
    schedule: ScheduleConfigDto;
    onSave: (next: ScheduleConfigDto) => Promise<void>;
  } = $props();

  let enabled = $state(false);
  let slots = $state<ScheduleSlot[]>(Array.from({ length: 168 }, () => ({ mode: "unlimited" })));
  let rttEnabled = $state(false);
  let spikeThresholdMs = $state(50);
  let minFloorKib = $state(256);
  let detectFullscreen = $state(false);
  let paintMode = $state<"unlimited" | "cap_2mb" | "cap_5mb" | "paused">("cap_2mb");
  let painting = $state(false);
  let saving = $state(false);
  let savedNote = $state<string | null>(null);

  $effect(() => {
    enabled = schedule.enabled;
    slots =
      schedule.slots.length === 168
        ? schedule.slots.map((s) => ({ ...s }))
        : Array.from({ length: 168 }, () => ({ mode: "unlimited" }));
    rttEnabled = schedule.adaptive.enabled;
    spikeThresholdMs = schedule.adaptive.spikeThresholdMs;
    minFloorKib = Math.max(64, Math.round(schedule.adaptive.minFloorBps / 1024));
    detectFullscreen = schedule.adaptive.detectFullscreen;
  });

  function slotFromBrush(): ScheduleSlot {
    switch (paintMode) {
      case "cap_2mb":
        return { mode: "cap_bps", bps: 2_000_000 };
      case "cap_5mb":
        return { mode: "cap_bps", bps: 5_000_000 };
      case "paused":
        return { mode: "paused" };
      default:
        return { mode: "unlimited" };
    }
  }

  function applyCell(idx: number) {
    slots[idx] = slotFromBrush();
    slots = [...slots];
  }

  function cycleCell(idx: number) {
    const cur = slots[idx] ?? { mode: "unlimited" };
    if (cur.mode === "unlimited") slots[idx] = { mode: "cap_bps", bps: 5_000_000 };
    else if (cur.mode === "cap_bps" && cur.bps > 2_000_000) slots[idx] = { mode: "cap_bps", bps: 2_000_000 };
    else if (cur.mode === "cap_bps") slots[idx] = { mode: "paused" };
    else slots[idx] = { mode: "unlimited" };
    slots = [...slots];
  }

  function slotClass(slot: ScheduleSlot | undefined): string {
    if (!slot || slot.mode === "unlimited") return "unlim";
    if (slot.mode === "paused") return "paused";
    return "capped";
  }

  function slotLabel(slot: ScheduleSlot | undefined): string {
    if (!slot || slot.mode === "unlimited") return "Unlimited";
    if (slot.mode === "paused") return "Paused";
    return `${(slot.bps / 1_000_000).toFixed(1)} MB/s`;
  }

  function applyPreset(preset: "unlimited" | "work" | "night") {
    const next: ScheduleSlot[] = [];
    for (let d = 0; d < 7; d += 1) {
      for (let h = 0; h < 24; h += 1) {
        if (preset === "unlimited") {
          next.push({ mode: "unlimited" });
        } else if (preset === "work") {
          const isWork = d < 5 && h >= 9 && h < 18;
          next.push(isWork ? { mode: "cap_bps", bps: 2_000_000 } : { mode: "unlimited" });
        } else {
          const isNight = h >= 0 && h < 7;
          next.push(isNight ? { mode: "unlimited" } : { mode: "cap_bps", bps: 5_000_000 });
        }
      }
    }
    slots = next;
    enabled = preset !== "unlimited";
  }

  function handleCellKey(e: KeyboardEvent, idx: number) {
    if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      cycleCell(idx);
      return;
    }
    const moveMap: Record<string, number> = {
      ArrowRight: 1,
      ArrowLeft: -1,
      ArrowDown: 24,
      ArrowUp: -24,
    };
    const delta = moveMap[e.key];
    if (delta !== undefined) {
      e.preventDefault();
      const target = Math.max(0, Math.min(167, idx + delta));
      const el = (e.currentTarget as HTMLElement)
        .closest(".sched-grid")
        ?.querySelector<HTMLButtonElement>(`[data-slot-idx="${target}"]`);
      el?.focus();
    }
  }

  async function save() {
    saving = true;
    savedNote = null;
    try {
      await onSave({
        enabled,
        slots,
        adaptive: {
          enabled: rttEnabled,
          spikeThresholdMs: Math.max(20, Math.min(500, spikeThresholdMs)),
          minFloorBps: Math.max(64, minFloorKib) * 1024,
          detectFullscreen,
        },
      });
      savedNote = "Schedule & throttling saved.";
    } finally {
      saving = false;
    }
  }
</script>

<svelte:window onpointerup={() => (painting = false)} />

<div class="sched-root">
  <div class="row-top">
    <label class="check">
      <input type="checkbox" bind:checked={enabled} />
      <span>Enable 7×24 Time-of-Day Speed Curve (local time)</span>
    </label>
    <div class="presets">
      <button type="button" class="mini" onclick={() => applyPreset("unlimited")}>Always Unlimited</button>
      <button type="button" class="mini" onclick={() => applyPreset("work")}>Work Hours 2 MB/s</button>
      <button type="button" class="mini" onclick={() => applyPreset("night")}>Night Full / Day 5 MB/s</button>
    </div>
  </div>

  <div class="brush-row" role="radiogroup" aria-label="Schedule brush">
    <span class="muted">Brush:</span>
    {#each [
      { id: "unlimited", label: "Unlimited" },
      { id: "cap_5mb", label: "5 MB/s" },
      { id: "cap_2mb", label: "2 MB/s" },
      { id: "paused", label: "Paused" },
    ] as b (b.id)}
      <button
        type="button"
        role="radio"
        aria-checked={paintMode === b.id}
        class="mini"
        class:active={paintMode === b.id}
        onclick={() => (paintMode = b.id as typeof paintMode)}
      >
        {b.label}
      </button>
    {/each}
    <span class="muted legend">Click/drag or Space/Enter to cycle</span>
  </div>

  <div class="sched-grid" role="grid" aria-label="Weekly speed schedule">
    <div class="hour-hdr"></div>
    {#each HOURS as h (h)}
      <div class="hour-hdr num">{h}</div>
    {/each}

    {#each DAYS as day, d (day)}
      <div class="day-lbl">{day}</div>
      {#each HOURS as h (h)}
        {@const idx = d * 24 + h}
        {@const slot = slots[idx]}
        <button
          type="button"
          class={`cell ${slotClass(slot)}`}
          data-slot-idx={idx}
          aria-label={`${day} ${h}:00 — ${slotLabel(slot)}`}
          title={`${day} ${h}:00 — ${slotLabel(slot)}`}
          onpointerdown={() => {
            painting = true;
            applyCell(idx);
          }}
          onpointerenter={() => {
            if (painting) applyCell(idx);
          }}
          onkeydown={(e) => handleCellKey(e, idx)}
        ></button>
      {/each}
    {/each}
  </div>

  <div class="rtt-box">
    <label class="check">
      <input type="checkbox" bind:checked={rttEnabled} />
      <span>Adaptive RTT / Bufferbloat Throttling (zero probes when idle)</span>
    </label>
    <p class="muted note">
      Uses only active download connection RTT EWMA vs baseline. Emits zero background network packets when no downloads are running.
    </p>
    <div class="grid2">
      <label class="field">
        <span>Spike threshold (ms, 20–500)</span>
        <input type="number" min="20" max="500" bind:value={spikeThresholdMs} />
      </label>
      <label class="field">
        <span>Minimum floor (KiB/s)</span>
        <input type="number" min="64" step="64" bind:value={minFloorKib} />
      </label>
    </div>
    <label class="check">
      <input type="checkbox" bind:checked={detectFullscreen} />
      <span>Opt-in fullscreen/meeting detection (Wayland &amp; macOS permission caveats apply)</span>
    </label>
  </div>

  <div class="actions">
    {#if savedNote}<span class="saved">{savedNote}</span>{/if}
    <button type="button" class="btn primary" disabled={saving} onclick={() => void save()}>
      {saving ? "Saving…" : "Save schedule"}
    </button>
  </div>
</div>

<style>
  .sched-root {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    font-size: var(--fs-xs);
  }
  .row-top,
  .brush-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--sp-2);
    flex-wrap: wrap;
  }
  .brush-row {
    justify-content: flex-start;
  }
  .presets {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .legend {
    margin-left: auto;
  }
  .sched-grid {
    display: grid;
    grid-template-columns: 36px repeat(24, minmax(14px, 1fr));
    gap: 2px;
    align-items: center;
    user-select: none;
    overflow-x: auto;
  }
  .hour-hdr,
  .day-lbl {
    font-size: 10px;
    color: var(--text-muted);
    text-align: center;
  }
  .day-lbl {
    text-align: left;
    font-weight: var(--fw-medium);
  }
  .cell {
    height: 18px;
    border: var(--hairline) solid var(--line-hairline);
    border-radius: 2px;
    cursor: pointer;
    padding: 0;
  }
  .cell.unlim {
    background: var(--bg-surface);
  }
  .cell.capped {
    background: var(--accent);
    border-color: var(--accent);
  }
  .cell.paused {
    background: var(--status-warning);
    border-color: var(--status-warning);
  }
  .cell:focus-visible {
    outline: 2px solid var(--focus-ring);
    outline-offset: 1px;
  }
  .rtt-box {
    padding: var(--sp-2);
    border: var(--hairline) solid var(--line-hairline);
    border-radius: var(--radius-sm);
    background: var(--bg-app);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .note {
    margin: 0;
  }
  .grid2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--sp-2);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 3px;
    color: var(--text-secondary);
  }
  .field input {
    height: 26px;
    padding: 0 6px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-surface);
    color: var(--text-primary);
    font-size: var(--fs-xs);
  }
  .check {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .actions {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-2);
  }
  .saved {
    color: var(--status-success);
  }
  .muted {
    color: var(--text-muted);
  }
  .mini {
    padding: 2px 6px;
    border: var(--hairline) solid var(--line-strong);
    border-radius: var(--radius-sm);
    background: var(--bg-subtle);
    color: var(--text-primary);
    font-size: 11px;
    cursor: pointer;
  }
  .mini.active {
    background: var(--bg-selected);
    border-color: var(--accent);
    font-weight: var(--fw-semibold);
  }
  .btn.primary {
    height: 26px;
    padding: 0 var(--sp-2);
    border-radius: var(--radius-sm);
    border: 0;
    background: var(--accent);
    color: var(--on-accent);
    font-size: var(--fs-xs);
    font-weight: var(--fw-medium);
    cursor: pointer;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
</style>
