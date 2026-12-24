# MASTER — Downdeck Desktop Utility Design System

**Status:** Approved. Amended for Phase 8 (OpenSpec change `phase-8-downdeck-rebrand-and-ui`).
**Scope:** `apps/desktop/` (Tauri v2 WebView UI: Svelte 5 + Vite + TypeScript). The colour, type and icon rules also apply to `apps/web/` and `apps/extension/`.
**Authoring method:** `ui-ux-pro-max` skill queried locally (`--design-system`, `--domain ux`), then **strictly filtered** to native desktop-utility ergonomics. See §0 for what was accepted and rejected.

> **This is a utility, not a website.** Reference points: Linear (density, keyboard-first), Raycast (command palette), Windows 11 Settings/Task Manager and macOS Activity Monitor/Finder (native restraint). There are **no** hero sections, marketing copy, glassmorphism/backdrop-blur, gradients, glows, or decorative motion anywhere in this app. Every element earns its pixels by showing a number or enabling an action. Phase 8 allows exactly two exceptions: one theme-aware illustration in the empty list and one first-run card that can be dismissed for good (§5.2).

---

## 0. Skill Output Audit (what `ui-ux-pro-max` returned vs. what this system adopts)

Query: `"desktop utility dense data table download manager" --design-system`.

| Skill recommendation | Decision | Reason |
| :--- | :--- | :--- |
| Pattern **"Enterprise Gateway"** (hero, solutions-by-industry, client logos, "Contact Sales") | **REJECTED** | SaaS marketing landing pattern; irrelevant to a local utility. No landing/hero/CTA sections exist. |
| Style **"Data-Dense Dashboard"** (minimal padding, grid layout, row highlight on hover, max data visibility) | **ACCEPTED** | Matches the 34–36 px dense table. Its a11y requirements are adopted verbatim: contrast-text-4.5, keyboard, visible-focus, reduced-motion. |
| Palette primary `#1E40AF`, accent `#D97706` "CTA" | **ADAPTED** | Neutral cool-gray surfaces + one blue accent (`#1f5fd1` light / `#6ea4ff` dark). Amber is demoted to the *warning* status color, never a CTA. All values re-verified for WCAG AA (§2). |
| Typography **Fira Code / Fira Sans** via Google Fonts `@import` | **REJECTED (network font fetch)** | The WebView CSP forbids remote fonts/styles and the app must work offline. Since Phase 8, a local Latin subset of the variable font `Manrope` (WOFF2, ≤ 40,000 B, OFL-1.1) is bundled; the OS UI stack is the fallback, and numbers use the OS monospace font (§3). |
| UX rule: visible focus ring on every interactive control | **ACCEPTED** (High severity) | §7. |
| UX rule: WCAG 2.2 AA *Focus Not Obscured (Minimum)* — offset sticky UI with `scroll-padding` | **ACCEPTED** | Sticky table header + bottom drawer both obscure focus; `scroll-padding-block` is mandatory (§5.2). |
| `Stack: svelte` guideline query for virtualized tables | **No match in skill DB** | Skill returned "No matches"; virtualization guidance in §5.2 is therefore derived from `@tanstack/svelte-virtual` docs and the locked SLOs, not from the skill. |

---

## 1. Design Principles

1. **Numbers first.** Speed, size, percent, ETA, hash are the content. They are monospace, tabular, right-aligned, never truncated without a tooltip.
2. **Density with air where it counts.** Rows 34–36 px; 4 px spacing grid; 8 px between groups. Touch-sized targets are *not* a goal on desktop, but pointer hit-areas are never `< 24 × 24 px` (WCAG 2.2 AA *Target Size (Minimum)*).
3. **Keyboard parity.** Every pointer action has a key path; the app is fully operable without a mouse (§7).
4. **OS-native feel.** Follow `prefers-color-scheme` by default; respect OS accent only for focus ring selection if the platform exposes it (never required). Use the bundled `Manrope` subset with the OS UI stack as its fallback, OS monospace for numbers, OS window chrome (no custom title bar), OS scrollbars (thin overlay styling allowed, never hidden).
5. **Calm by default.** No animation except 100–150 ms opacity/transform feedback on state change. `prefers-reduced-motion: reduce` disables all of it, including the segment-map pulse.
6. **Never lie about state.** The UI shows daemon truth: if the daemon is unreachable the entire shell shows a *Disconnected* banner with Retry; progress never extrapolates beyond one tick (≤ 1 s) without server data.
7. **Zero privileged WebView.** The WebView holds no tokens, sockets, or filesystem paths it could not already display (see `tauri-desktop-shell` spec). UI affordances that need files (relink, choose directory) go through Rust commands, never raw FS.

---

## 2. Color — Semantic CSS Custom Properties

Theme resolution order: `data-theme="light|dark"` attribute on `<html>` (manual toggle persisted in desktop UI state) → else `prefers-color-scheme`. Tokens are the **only** place raw hex appears; components reference semantic names.

This is the Downdeck palette. `check-tokens.test.mjs` computes 24 pairs in both themes (48 checks, WCAG 2.x relative luminance), including every status colour on hovered and selected rows. `AA` = ≥ 4.5:1 for text, ≥ 3:1 for UI graphics/focus.

```css
:root {
  --bg-app:          #f5f8ff;                  /* window background, sidebar */
  --bg-surface:      #ffffff;                  /* table, drawer, dialogs */
  --bg-subtle:       #edf2fc;                  /* headers, secondary buttons */
  --bg-hover:        #e6f0ff;                  /* row and control hover */
  --bg-selected:     #d8e7ff;                  /* selected row, active filter */
  --bg-overlay:      rgba(11, 18, 32, 0.45);   /* modal scrim, flat, NO blur */
  --line-hairline:   #d6e2f5;                  /* 1px separators, decoration only */
  --line-strong:     #73839e;                  /* 3.83:1 on surface; input borders, segment-map outline */
  --text-primary:    #0b1220;                  /* 18.72:1 on surface */
  --text-secondary:  #33415c;                  /* 10.23:1 on surface */
  --text-muted:      #52607a;                  /* 6.33:1 on surface */
  --accent:          #1f5fd1;                  /* 5.80:1 on surface */
  --accent-hover:    #184db0;                  /* 7.69:1 below --on-accent */
  --on-accent:       #ffffff;                  /* 5.80:1 on accent */
  --status-success:  #0f7050;                  /* 6.08:1 on surface */
  --status-warning:  #945700;                  /* 5.79:1 on surface */
  --status-danger:   #bd2f25;                  /* 5.83:1 on surface */
  --on-danger:       #ffffff;                  /* 5.83:1 on danger */
  --status-info:     #184db0;                  /* 7.69:1 on surface */
  --focus-ring:      #1f5fd1;                  /* 2px solid, 2px offset; 5.46:1 on app */
}

/* The implementation holds these values twice: under `:root[data-theme="dark"]` and under
   `@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { … } }`.
   `check-tokens.test.mjs` compares both blocks. */
:root[data-theme="dark"] {
  --bg-app:          #0b1220;                  /* window background, sidebar */
  --bg-surface:      #111b2e;                  /* table, drawer, dialogs */
  --bg-subtle:       #18243b;                  /* headers, secondary buttons */
  --bg-hover:        #1e2c45;                  /* row and control hover */
  --bg-selected:     #19325c;                  /* selected row, active filter */
  --bg-overlay:      rgba(0, 0, 0, 0.6);       /* modal scrim, flat, NO blur */
  --line-hairline:   #243554;                  /* 1px separators, decoration only */
  --line-strong:     #6c80a1;                  /* 4.29:1 on surface; input borders, segment-map outline */
  --text-primary:    #f1f5fd;                  /* 15.75:1 on surface */
  --text-secondary:  #c3d2ec;                  /* 11.27:1 on surface */
  --text-muted:      #9aaec9;                  /* 7.59:1 on surface */
  --accent:          #6ea4ff;                  /* 6.89:1 on surface */
  --accent-hover:    #8ab6ff;                  /* 9.10:1 below --on-accent */
  --on-accent:       #0b1220;                  /* 7.50:1 on accent */
  --status-success:  #3dd69f;                  /* 9.27:1 on surface */
  --status-warning:  #f0b43a;                  /* 9.25:1 on surface */
  --status-danger:   #ff7b72;                  /* 6.82:1 on surface */
  --on-danger:       #0b1220;                  /* 7.42:1 on danger */
  --status-info:     #6cc0ff;                  /* 8.70:1 on surface */
  --focus-ring:      #6ea4ff;                  /* 2px solid, 2px offset; 7.50:1 on app */
}
```

**Rules**
- Status is **never color-only**: every status color is paired with an icon glyph and a text label (`Active`, `Paused`, `Failed`, …).
- `--line-hairline` is decoration (about 1.3:1 by design, like native OS separators); anything that conveys *interactive boundary* (inputs, buttons, segment-map frame) uses `--line-strong`.
- Hover = `--bg-hover`; selected = `--bg-selected`; selected + hover = selected (no stacking). Muted text on a selected row is acceptable (≥ 5:1).
- Windows High Contrast / `forced-colors: active`: drop custom backgrounds; rely on system colors (`Canvas`, `CanvasText`, `Highlight`, `LinkText`); keep 1 px borders and focus ring via `outline: 2px solid Highlight`.
- Forbidden: `backdrop-filter`, `filter: blur()`, `linear-gradient/radial-gradient` backgrounds, `box-shadow` glows. A single `0 4px 16px rgba(0,0,0,.18)` elevation shadow is allowed *only* for popovers, menus, and the palette.

---

## 3. Typography

| Role | Stack | Notes |
| :--- | :--- | :--- |
| UI sans | `"Manrope", system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", "SF Pro Text", Roboto, "Noto Sans", "Helvetica Neue", Arial, sans-serif` | `Manrope` is a local WOFF2 file with `font-display: swap`. It covers Latin; other scripts use the native stack. No remote fonts. The extension uses only the native stack. |
| Numeric / mono | `"JetBrains Mono" (only if installed), ui-monospace, "SF Mono", "Cascadia Mono", "Cascadia Code", Menlo, Consolas, "Liberation Mono", monospace` | **All** speeds, sizes, percentages, ETAs, counts, hashes, segment offsets. |

```css
:root {
  --font-sans: "Manrope", system-ui, -apple-system, "Segoe UI Variable Text", "Segoe UI", "SF Pro Text", Roboto, "Noto Sans", "Helvetica Neue", Arial, sans-serif;
  --font-mono: "JetBrains Mono", ui-monospace, "SF Mono", "Cascadia Mono", "Cascadia Code", Menlo, Consolas, "Liberation Mono", monospace;

  --fs-xs: 11px;  /* badges, column hints   — line-height 14px */
  --fs-sm: 12px;  /* table cells, sidebar   — line-height 16px */
  --fs-md: 13px;  /* default body, inputs   — line-height 18px */
  --fs-lg: 15px;  /* drawer title, dialogs  — line-height 20px */
  --fs-xl: 18px;  /* empty-state headline   — line-height 24px */
  --fw-regular: 400; --fw-medium: 500; --fw-semibold: 600;
}
.num { font-family: var(--font-mono); font-variant-numeric: tabular-nums; font-feature-settings: "tnum" 1, "zero" 1; text-align: right; }
```

- Base size is **13 px** (matches Windows 11 / macOS utility density). Users may scale via OS text scaling and an in-app *Interface size* setting (`Compact 12 / Default 13 / Comfortable 14`), which scales `--fs-*` and `--row-h` together.
- No text is below 11 px. No ALL-CAPS body text; column headers use sentence case at `--fs-xs` + `--fw-semibold` + `--text-secondary`.
- Byte formatting: IEC (`KiB/MiB/GiB`) with at most 1 decimal (`214.3 MiB`), speeds as `MB/s` decimal (`112.0 MB/s`) to match the `>= 125 MB/s` SLO wording — the unit toggle (IEC/SI) is a setting. ETA: `4s`, `2m 05s`, `1h 12m`, `—` when unknown. Hashes: first 8 + `…` + last 8 chars, full value in tooltip + copy button.

---

## 4. Spacing, Sizing, Shape

```css
:root {
  --sp-1: 4px; --sp-2: 8px; --sp-3: 12px; --sp-4: 16px; --sp-5: 24px;
  --row-h: 36px;            /* default; Compact density = 34px; never below 34px */
  --header-h: 32px;
  --toolbar-h: 40px;
  --status-h: 24px;
  --sidebar-w: 224px;       /* collapsed: 48px (icon rail) */
  --drawer-h: 280px;        /* bottom inspector default; resizable 160–60% of window */
  --radius-sm: 4px;         /* buttons, inputs, badges */
  --radius-md: 6px;         /* popovers, palette, dialogs */
  --hairline: 1px;          /* always 1 device-independent px; use border, not box-shadow */
}
```

- Table rows use `box-sizing: border-box` with a `1px` bottom hairline *inside* the row height so virtualization math (`estimateSize = var(--row-h)`) stays exact.
- No card-in-card nesting; no rounded “cards” around the table. Panels are separated by hairlines only.
- Minimum window size: `720 × 480`. Default `1100 × 680`. Layout never requires horizontal page scroll; the table scrolls horizontally inside its own viewport if columns exceed width.

---

## 5. Layout & Components

```text
┌───────────────────────────────────────────────────────────────────────────────────────────┐
│ OS title bar (native)                                                                     │
├────────────┬──────────────────────────────────────────────────────────────────────────────┤
│ SIDEBAR    │ TOOLBAR  [+ Add URL] [▶ Resume] [⏸ Pause] [⏸ Pause all]   [Search ⌘K] [⚙]    │
│ (collapsib)├──────────────────────────────────────────────────────────────────────────────┤
│ Queue      │ ☐ Name              Size   Progress   Speed    ETA   Proto  Status  Added   │ ← sticky header (32px)
│  All 50,000│ ☐ ubuntu.iso      4.6 GiB   ███▌ 41%  112 MB/s  36s    H2    Active  12:04   │ ← 36px rows, virtualized
│  Active  4 │ ☐ …                                                                         │
│  Queued 12 │                                                                              │
│  Paused  2 ├──────────────────────────────────────────────────────────────────────────────┤
│  Needs     │ INSPECTOR DRAWER  ▾   ubuntu.iso   [H2]  [⏸ Pause] [Hand off…] [⋯ More]     │
│  attention1│ Segment map: ▕▇▇▇▇▇▇▒▒▒░░░░▏  [0,178M) cur 140M 21 MB/s │ …                    │
│  Completed │                                                                              │
│  Failed  1 │                                                                              │
│ Categories │                                                                              │
│ ──────────│──────────────────────────────────────────────────────────────────────────────┤
│ ● Daemon ▪ │ STATUS BAR   ↓ 128.5 MB/s · 4 active · 12 queued · Portable                  │
│ Portable   │                                                                              │
└────────────┴──────────────────────────────────────────────────────────────────────────────┘
```

### 5.1 Collapsible Left Sidebar
- Width `--sidebar-w` (224 px) expanded, 48 px icon rail collapsed (`Ctrl/Cmd+B` toggles; persisted).
- **Queue filters (single-select, with live counts):** `All`, `Active`, `Queued`, `Paused`, `Completed`, `Failed`, and only when they are not empty `Needs attention` (expired links) and `Cancelled`. Counts come from daemon aggregates, never from counting rows client-side. `Needs attention` uses `--status-warning` + a refresh glyph.
- **Categories:** daemon-defined categories from `/v1/rules` and `/v1/settings` (Documents, Video, Compressed, Programs, Music, Images, Other) with counts; each is a filter chip, multi-select with `Ctrl/Cmd+click`.
- **Footer cluster (pinned to bottom):** *Daemon status pill* — `● Connected` (`--status-success`), `◐ Starting…` (`--status-info`), `○ Disconnected — Retry` (`--status-danger`), showing daemon version on hover; *Portable Mode badge* — shown only when the daemon reports `portable: true` (`GET /v1/health`), tooltip: data directory path.
- Active filter indicated by `--bg-selected` + a 2 px `--accent` leading bar (not color-only: label is `font-weight: 600`).

### 5.2 Virtualized 50,000-Row Table (`@tanstack/svelte-virtual`)
- **Engine:** `createVirtualizer` with fixed `estimateSize: () => rowHeightPx`, `overscan: 12`, row keys = download `id` (ULID/UUIDv7), `scrollPaddingStart = header-h`, `scrollPaddingEnd = drawer collapsed ? 0 : drawer-h` (satisfies WCAG 2.2 *Focus Not Obscured*).
- **Data model:** the UI holds a **windowed cache**, not 50 k objects: `GET /v1/downloads?state=&category=&limit=…&cursor=` pages of 500; a sparse `Map<id,Row>` keeps only rows within ±3 viewport heights plus selected ids. History (`/v1/history/search`, FTS5 `< 50 ms` p95 at 50 k+ rows) uses the same table component with debounced (120 ms) queries.
- **Render budget:** ≤ 40 DOM rows live; per-row ≤ 12 cells; progress bars are a single `<div>` with `transform: scaleX()` (compositor-only), never `width` animation; no per-row `box-shadow`, no per-row icons loaded from the network (inline SVG sprite).
- **Live updates:** `ProgressBatch` frames (default `100 ms`) are coalesced client-side into one `requestAnimationFrame` flush; only *visible* rows with changed ids are patched (fine-grained Svelte 5 runes `$state` per row record, not a re-created array).
- **Columns (default):** `☐`, Name (flex, ellipsis + tooltip), Size, Progress (bar + `%`), Speed, ETA, Protocol (`H1/H2/H3`), Status, Added. Optional: Category, Destination, Hash status, MOTW. Columns are resizable (drag 1 px hairline handle, min 48 px), reorderable, show/hide via header context menu; `num` columns right-aligned mono.
- **Sticky sortable header:** `position: sticky; top: 0` (inside the scroll viewport); click toggles ↑/↓ (`aria-sort`); sort is **server-side** for the queue/history (daemon-ordered), client-side only for ≤ 500 loaded rows.
- **Selection model:** click = single; `Ctrl/Cmd+click` toggle; `Shift+click` range (by index, using the loaded window + server count); `Ctrl/Cmd+A` selects *all matching the current filter* (represented as a filter-selection token, not 50 k ids). Selection survives scroll/virtualization.
- **Keyboard:** `↑/↓` move focus, `Home/End`, `PgUp/PgDn`; `Space` toggle pause/resume on focused/selected; `Enter` open Inspector (focus moves into drawer; `Esc` returns); `Delete` = remove from list (confirmation toast with Undo for 8 s; `Shift+Delete` = delete file too, requires a confirm dialog); `F2` rename-before-start where state allows; `Ctrl/Cmd+C` copies URL(s).
- **Context menu (`contextmenu` / `Shift+F10` / Menu key):** Pause/Resume, Open file, Open folder, Copy URL, Smart Refresh, Relink, Verify…, Change priority (Normal / Sequential / Head+Tail preview), Move to category, Retry from zero, Remove, Delete file.
- **ARIA:** `role="grid"` with `aria-rowcount`/`aria-rowindex` set to *total* counts so assistive tech sees 50,000 rows though ~40 are in the DOM; `aria-activedescendant` for the focused row; status announcements via a single polite live region (`"ubuntu.iso completed"`), throttled to ≤ 1 per second.
- **Empty / error states** are one line of text + one action (e.g. `No downloads yet — Press Ctrl+V to add a URL from the clipboard`). Only the empty *All* list also shows an illustration: one inline SVG that uses the colour tokens. Filtered lists and errors show none.
- **First-run card:** one card below the empty state with *Add download*, *Connect browser extension* and *Choose default folder*. It is dismissed once (`firstRunDismissed`), never blocks the interface and never returns.

### 5.3 Inspector Drawer (bottom by default; right-side when window width ≥ 1400 px)
- Toggle: `Enter` on a row, `Ctrl/Cmd+I`, or double-click; resizable via a 1 px hairline splitter with a 6 px hit area; remembered.
- **Header strip:** file name · protocol badge (`H1` / `H2` / `H3`) · `MOTW` badge (shown when MOTW was applied; tooltip names the mechanism: `Zone.Identifier` / `com.apple.quarantine` / `user.xdg.origin.url`) · state badge · dock toggle · close. **Actions:** the first four that apply to the state, one of them primary; the rest are under `More`. The order is `Smart Refresh` (only when `AwaitingRefresh`), `Resume` or `Pause`, `Open`, `Relink` (only when the file is missing or moved), `Show in folder`, `Verify` (BLAKE3 instantly from the stored root, or SHA-256 / SHA-512 / MD5 → `POST /v1/downloads/{id}/verify`), `Restart from 0`, `Hand off…`, `Preview in player`, `Extract`, `Cancel`, `Delete file…`.
- **Live Multi-Segment Map Visualizer:** one horizontal track (height 20 px, `--line-strong` 1 px outline, `--bg-subtle` fill) spanning `[0, total_bytes)`:
  - Each segment `[start, end)` is a block positioned by percentage; fill = verified portion up to `cursor` in `--accent`, in-flight unverified span in `--accent` at 45 % tint (a **pattern** — diagonal hatch — *not* just opacity, for color-independence), remaining in `--bg-subtle`.
  - A 2 px solid marker shows the **verified cursor** (strictly at 1 MiB block boundaries, as persisted) distinct from the in-flight write head.
  - Segment boundaries are 1 px `--bg-surface` gaps. Tail-hedge duplicates are drawn as a thin second lane under their segment. `HeadTailPreview` head/tail zones are outlined with a dashed `--status-info` border.
  - Below the track, a dense mono list: `#id  [start, end)  cursor  speed  conns`. Hover on a block ↔ highlights the list row and vice-versa; keyboard: `←/→` moves between segments, `Enter` copies the `[start,end)` range.
  - Redraw ≤ 10 Hz via `<canvas>` for > 64 segments (SVG/DOM otherwise); respects `prefers-reduced-motion` by disabling the head-pulse only (data still updates).
  - Accessible equivalent: the mono list *is* the text alternative (`role="table"`); the canvas is `aria-hidden`.
- **Tabs:** `Overview` (why it is slow, address, folder, size, hashes, signature, *Export receipt* and *Verify receipt*, with ETag and Last-Modified under *Technical details*), `Segments` (map + list), `Peers` (BitTorrent only), `Log` (last 200 events).

### 5.4 `Ctrl+K` / `Cmd+K` Command Palette
- Centered popover (`--radius-md`, width `min(640px, 90vw)`, top offset 12 vh), flat `--bg-overlay` scrim, **no blur**.
- Single input + result list (virtualized if > 100). Prefix modes: *(none)* = commands + history search; `>` = commands only; `+` or a pasted URL = **Quick Add** (`Enter` enqueues; `Ctrl+Enter` enqueue paused); `/` = FTS5 history search (`GET /v1/history/search`, debounced 120 ms; sanitization is daemon-side; shows `elapsed_ms`).
- **Commands:** Add URL, Pause all, Resume all, Speed-limit presets (`Unlimited`, `1 MB/s`, `5 MB/s`, `10 MB/s`, `50 MB/s`, `Custom…`), Toggle Silent Mode, Toggle Drop Basket, Open Settings, Open Routing Rules, Open Schedule, Toggle theme, Toggle sidebar, Check for updates, Open data folder.
- `↑/↓` navigate, `Enter` run, `Tab` autocompletes a mode prefix, `Esc` closes and returns focus to the previous element. Recently used commands float to the top (stored locally, no telemetry).
- Registered as an in-app shortcut only (no OS-global hotkey in Phase 2; a global “Quick Add” hotkey is deferred).

### 5.5 Silent Toast-Only Mode
- When enabled, **no** window is raised or focused on download start/finish, and the main window is never un-minimized by app events. Feedback is OS-native notifications (`tauri-plugin-notification`) for `Completed`, `DownloadFailed`, and `SmartRefreshRequired` only, coalesced (max 1 per 2 s; “12 downloads completed” rollup).
- Optional per-event toggles in Settings. In-app, a non-blocking toast stack (max 3 visible, 5 s, `aria-live="polite"`, `Esc` dismisses) appears only when the window is visible.
- Never steals focus; never plays sound unless the user enables sounds.

### 5.6 Optional Always-on-Top Floating Drop Basket
- Separate tiny undecorated window (`280 × 184`, so that five items fit, `alwaysOnTop`, `skipTaskbar`, resizable off), created on demand via `WebviewWindowBuilder` and **destroyed** when disabled or when the app minimizes to tray without the basket enabled (RAM SLO).
- Accepts dropped URLs/text and `.txt`/`.metalink`-style link lists (Phase 2: URLs & text only; file parsing happens in Rust, not the WebView). Shows a drop target outline in `--accent` (dashed), tray of the last 5 enqueued items with state badge, and global speed. `Esc` or the close control hides it. Position remembered (§5.9). The window can be dragged by its header; this needs exactly one extra permission, `core:window:allow-start-dragging`.
- Wayland note: `alwaysOnTop` is compositor-dependent; the setting shows an inline caveat when running under Wayland (feature degrades gracefully to a normal window).

### 5.7 Visual Smart Routing Rule Editor
- Part of `Settings → Routing & Automation`, master-detail: ordered rule list (drag handle + `Alt+↑/↓` to reorder; rows show name · match summary · target dir · enabled switch) and a form for the selected rule bound to `RoutingRuleSpec` (priority, enabled, name, `match_domain_glob`, `match_mime_glob`, `match_ext_glob`, `match_url_regex`, `min/max_size_bytes`, `target_dir`, `filename_template`, `category`).
- **Live preview:** typing a sample URL/filename (or choosing a recent download) evaluates rules *in the daemon* (dry-run) and highlights the winning rule plus the rendered destination path and sanitized filename; invalid regex/globs show inline errors from the daemon's validation (never a client-side regex engine that could diverge).
- CRUD over `GET/POST/DELETE /v1/rules`; edits are staged and applied with an explicit **Save** (no auto-save of destructive changes). `target_dir` picked through a Rust-side native dialog command (path validated by the daemon, never trusted from the WebView).

### 5.8 Time-of-Day Speed Curves & Adaptive Smart Throttling Controls
- **Speed Curve editor:** a 7 × 24 weekly grid (rows = weekdays, columns = hours, 28 px cells ≥ 24 px hit-target). Click/drag paints the active *profile* (`Unlimited`, `Limited: N MB/s`, `Paused (queue only)`), with a legend using fills **plus** distinct hatch patterns. Keyboard: arrow keys move, `Space`/`1–3` paints. Profiles are listed above the grid and editable. Timezone = local, DST-aware (daemon evaluates).
- **Queue scheduler:** start/stop windows and “after completion: nothing / sleep / hibernate / shutdown (confirm)”.
- **Adaptive Smart Throttling panel:** master switch (`Adaptive RTT / bufferbloat throttling`), target ceiling (`MB/s`), sensitivity (`Gentle / Balanced / Aggressive` mapping to RTT-inflation thresholds), live readout (mono): `RTT base 18 ms · RTT now 24 ms · inflation 1.33× · limit 94 MB/s · state Holding`, and a 60-second sparkline (canvas, ≤ 2 Hz). Copy explains the mechanism in one sentence: backs off when measured RTT inflates; never inspects other apps or windows.

### 5.9 Remembered Window Geometry
- Persist `{x, y, width, height, maximized, monitorId, scaleFactor, sidebarCollapsed, sidebarWidth, drawerHeight, drawerDock, columns[], sort, theme, density}` as `ui-state.json` in the app's local data dir (Windows: `%LOCALAPPDATA%\downdeck-data\`; portable mode: `./data/`). Saved debounced (500 ms) on move/resize and synchronously **before** `window.destroy()` on tray-minimize.
- Restore via `WebviewWindowBuilder` using saved geometry after validating it intersects a currently attached monitor (≥ 64 × 64 px visible); otherwise center on primary at default size. Scale-factor changes recompute logical size. Never restore a window larger than the monitor work-area.

### 5.10 Settings
- One dialog with a search field and seven sections: *General & Appearance*, *Network & Speed*, *Routing & Automation*, *Browser & Media*, *Security & Trust*, *Saved Remotes*, *About Downdeck*. `Enter` in the search goes to the first match and focuses it; `Esc` clears the search first, then closes.
- Expert options (`synchronous=FULL`, write buffer, `argv` hook, SFTP host keys) are inside a closed *Advanced* disclosure. The search opens it.
- A form sends only the fields that changed. A saved secret is never shown again.

### 5.11 Other Components
- **Buttons:** 28 px height (toolbar), 24 px (dense), `--radius-sm`, label + optional icon; primary = `--accent` fill (one primary per surface), secondary = `--bg-subtle` + `--line-strong`, danger = `--status-danger` text/outline (filled only inside confirm dialogs).
- **Inputs:** 28 px, `--line-strong` border, `--focus-ring` on focus, inline error text under the field (`--status-danger` + icon).
- **Toast / Banner:** banners (Disconnected, Update available, Read-only mode) sit between toolbar and table, full width, 32 px, one action max.
- **Dialogs:** modal, `--radius-md`, max width 480 px, focus trapped, `Esc` cancels, primary action on the right (Windows) / right (macOS: default button rightmost), destructive confirmation requires typing nothing but naming the object (“Delete 3 files from disk?”).
- **Tooltips:** 500 ms delay, never the only carrier of essential info, dismissible with `Esc` (WCAG 1.4.13).
- **Icons:** one inline SVG set on a `24 × 24` grid, `currentColor`, round caps and joins. Default size `20 px` with stroke `1.75`; at `16 px` the stroke is `2.25`, so that lines stay about `1.5 px` wide. No icon font, no remote assets, no emoji or text glyphs as icons, no hexadecimal colour in an icon, and no drawing that imitates another company's mark.

### 5.12 Web Interface (`apps/web`)
- **Shared files:** the colours, the brand folder, the font, `controls.css`, `Dialog.svelte`, `WhySlow.svelte`, `focusTrap.ts`, `fileKind.ts` and `slowness.ts` are the same files as in `apps/desktop`. `npm run tokens:parity` fails when one copy changes.
- **Below `720 px`:** the sidebar becomes a strip of filter chips that scrolls sideways; each download takes two lines (name and state, then progress and speed); the page itself never scrolls sideways.
- **Touch:** below `720 px`, or with a coarse pointer, each control is at least `40 px` high.
- **Remove** always asks first, and says that the file on the server's disk stays.

### 5.13 Browser Extension (`apps/extension`)
- **Shared files:** `controls.css`, the icons, the brand mark and the colours are the same as in `apps/desktop`; `npm run tokens:parity` checks them.
- **Popup:** `340 px` wide, in three zones: the brand with the connection; the controls; what was sent, with the links to LinkGrabber and the settings.
- **Switches** have a track and a thumb. The place of the thumb shows the state, so it stays clear with `forced-colors`, and it does not move with `prefers-reduced-motion`.
- **Words:** say what happens for the person (“Pause capture 10s”, “Sent to Downdeck”, “Open Downdeck to finish setup”). A command line is never the first advice.

---

## 6. Motion

| Interaction | Allowed | Duration |
| :--- | :--- | :--- |
| Row hover / selected background | `background-color` | 0 ms (instant, native feel) |
| Drawer open/close, sidebar collapse | `transform`/`width` | 120 ms `ease-out` |
| Toast enter/exit | `opacity` | 120 ms |
| Palette open | `opacity` | 100 ms |
| Segment-map head pulse | opacity 0.6↔1 | 1 s loop (disabled under `prefers-reduced-motion`) |

No spring/bounce, parallax, skeleton shimmer (use static `—`), or looping decorative animations. Under `prefers-reduced-motion: reduce` every transition is 0 ms.

---

## 7. Accessibility & Keyboard Map (WCAG 2.2 AA target)

- **Focus:** every interactive element shows `outline: 2px solid var(--focus-ring); outline-offset: 2px`. Never `outline: none` without replacement. Focus is never trapped except in modals/palette.
- **Landmarks:** `header`(toolbar) · `nav`(sidebar) · `main`(table) · `aside`(inspector) · `footer`(status bar).
- **Global shortcuts** (Cmd on macOS replaces Ctrl): `Ctrl+K` palette · `Ctrl+N` / `Ctrl+V` (with table focused) add URL · `Ctrl+B` sidebar · `Ctrl+I` inspector · `Ctrl+,` settings · `Ctrl+F` focus history search · `Ctrl+Shift+P` pause all · `Ctrl+Shift+R` resume all · `F1` shortcut sheet (all shortcuts in one dialog; `Esc` closes it and returns the focus) · `Ctrl+W` hide to tray (destroys window per shell spec).
- **Screen readers:** table semantics per §5.2, live region for state changes, segment-map text alternative per §5.3, all icon-only buttons have `aria-label`.
- **Targets:** ≥ 24 × 24 px (WCAG 2.2 Target Size Minimum). **Dragging** always has a keyboard/click alternative (rule reordering, column resize via menu, speed-curve painting via keys).
- **Motion/contrast:** `prefers-reduced-motion`, `prefers-contrast: more` (switch `--line-hairline` → `--line-strong`), `forced-colors` handled per §2.

---

## 8. Performance & Resource Budget for UI

| Budget | Target | Enforcement |
| :--- | :--- | :--- |
| Scroll 50,000-row table | `60 fps` (p95 frame ≤ 16.7 ms; ≤ 1 % frames > 33 ms) | Playwright/WebDriver trace + `PerformanceObserver` long-frame test on the packaged app, 50 k seeded rows |
| Live DOM nodes in table | ≤ 40 rows × ≤ 12 cells | unit test on virtualizer output |
| Progress frame handling | 1 flush per `requestAnimationFrame`; `< 4 ms` main-thread per `ProgressBatch` of 50 items | microbenchmark in vitest + devtools trace |
| Active window memory (50 k rows + 4 active) | `< 180 MB` combined de-duplicated (Win: `WorkingSetPrivate` / Linux: PSS / macOS: `phys_footprint`; raw `sum(WorkingSet64)` printed alongside) | OS memory sampling harness (see tasks M2.3/M2.6) |
| Tray-idle memory | `< 40 MB` combined strict `sum(WorkingSet64)` (decimal MB, Win) / RSS (Unix), WebView destroyed, `0` `conhost.exe` | OS memory sampling harness |
| Frontend bundle (gzip) | JS ≤ 120 KB, CSS ≤ 20 KB (Svelte compile-time, no UI framework library) | `vite build` size assertion in `frontend-ci` |
| Cold window restore from tray | `< 500 ms` (empirical Win WebView2: `~350–400 ms`, ADR-005 note) | timed in e2e |

---

## 9. Explicit Non-Goals (UI)

Landing/marketing pages, onboarding carousels, illustrations other than the one in §5.2, avatars, theming marketplace, custom title bar/window chrome, glassmorphism/blur/vibrancy (despite Tauri's `window-vibrancy` availability), gradients/glows, in-app browser view, ads/promotions, telemetry/analytics SDKs, remote fonts/CDNs, light-dark “auto-schedule”.
