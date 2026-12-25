# Proposal: Phase 9 — Power-User & Ecosystem Features (Tiers 1–3)

## Motivation

Downdeck Phases 1–8 established a high-performance Rust download engine, cross-platform Tauri v2 desktop app, Remote Web UI, TUI, CLI, MCP server, and WXT browser extension with an IDM-style in-page video quality picker.

Phase 9 closes the remaining high-value capability gaps compared to IDM, JDownloader 2, AB Download Manager, and Downie across three structured tiers while preserving Downdeck's strict security gates, zero-gradient/zero-blur design system, and memory/bundle budgets.

## Milestones

| Milestone | Scope | Tier |
| :--- | :--- | :--- |
| **M9.1** | Smart Batch Wildcard URL Generator (`[01-24]`, `[a-z]`, `:step`) + In-Page Video Dropdown Subtitles / Thumbnail / Playlist toggles | Tier 1 |
| **M9.2** | Live Global & Per-Download Speed Sparklines (pure SVG, zero extra deps) + Connection/Disk Diagnostics | Tier 2 / 3 |
| **M9.3** | Named Download Queues (independent concurrency, speed caps, schedules, and post-queue power actions) | Tier 1 |
| **M9.4** | Watch Folder Auto-Import (`.torrent`, `.metalink`, `.txt`) + Smart Filename/Path Templates (`{category}/{host}/{year}-{month}/{title}.{ext}`) | Tier 2 / 3 |
| **M9.5** | One-Click FFmpeg Conversion / Audio Extraction Presets + Ephemeral Consented Cookie Handoff for `yt-dlp` | Tier 1 / 2 |
| **M9.6** | Pre-Add Duplicate & Manual Mirror Detection + LinkGrabber `HEAD` Probing + Mobile PWA Web Share Target | Tier 2 / 3 |

## Non-Negotiable Constraints

- Zero new npm runtime dependencies; keep Desktop, Web, and Extension security gates (`R-1..R-14`, `W-1..W-10`, Tauri security) green.
- All batch expansions, crawlers, and watch folders are strictly bounded (max 500 expanded URLs/line, SSRF-safe HTTP(S) only).
- Zero gradients, zero blur, zero `backdrop-filter`; all new UI components follow `Downdeck-Brand-Kit` tokens verbatim.
