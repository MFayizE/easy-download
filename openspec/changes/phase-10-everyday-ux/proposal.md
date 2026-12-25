# Proposal: Phase 10 — Effortless Everyday UX & Delight

## Motivation

Phases 1–9 delivered a high-performance Rust engine, brand-aligned UI redesign, IDM-style in-page video quality picker, named queues, watch folders, smart templates, and PWA Share Target.

Phase 10 eliminates the remaining everyday friction points that normal users encounter in traditional download managers (IDM, JDownloader, FDM): buried speed limits, intrusive video buttons on unwanted sites, cryptic HTTP error codes, tedious first-time setup, and lack of portable settings backup.

## Deliverables

1. **1-Click Status Bar Speed Limiter & Turtle Mode** — instant popover presets (`Unlimited`, `Turtle 512 KB/s`, `1 / 5 / 10 / 25 MB/s`) directly in `StatusBar.svelte`.
2. **Per-Site "Hide Video Button" Quick Mute** — 1-click `"Hide on this site"` inside the in-page video dropdown + 1-click restore in the extension popup (`videoButtonMutedHosts`).
3. **Plain-English Error Recovery Cards** — maps cryptic error states (`403/410`, `429/503`, `ENOSPC`, `Missing`) into plain-English explanations with 1-click recovery actions inside `InspectorDrawer`.
4. **Settings & Queues Backup Export/Import (`.json`)** — secret-free export/import of UI preferences and named queues in `GeneralSettings.svelte`.
5. **3-Step Guided Onboarding** — expands `EmptyDeck` First Steps to include **Video downloads (`yt-dlp` + `FFmpeg`)** alongside Browser Connection and Default Folder.
6. **Completion Sound & Quiet Hours Preferences** — opt-in completion chime with Quiet Hours respect in `GeneralSettings.svelte`.
