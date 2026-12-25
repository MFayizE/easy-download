# Proposal: Phase 10 — Effortless Everyday UX & Delight

## Motivation

Phases 1–9 delivered a high-performance Rust engine, brand-aligned UI redesign, IDM-style in-page video quality picker, named queues, watch folders, smart templates, and PWA Share Target.

Phase 10 eliminates the remaining everyday friction points that normal users encounter in traditional download managers (IDM, JDownloader, FDM): buried speed limits, intrusive video buttons on unwanted sites, cryptic HTTP error codes, tedious first-time setup, and lack of portable settings backup.

## Deliverables

1. **1-Click Status Bar Speed Limiter & Turtle Mode** — instant popover presets (`Unlimited`, `Turtle 512 KB/s`, `1 / 5 / 10 / 25 MB/s`) directly in `StatusBar.svelte`.
2. **Per-Site "Hide Video Button" Quick Mute** — 1-click `"Hide on this site"` inside the in-page video dropdown + 1-click restore in the extension popup (`videoButtonMutedHosts`).
3. **Plain-English Error Recovery Cards** — maps cryptic error states (`403/410`, `429/503`, `ENOSPC`, `Missing`) into plain-English explanations with 1-click recovery actions inside `InspectorDrawer`.
4. **Settings, Rules, Schedule & Queues Backup Export/Import (`.json`)** — secret-free export/import of daemon routing rules, schedule, UI preferences, and named queues in `GeneralSettings.svelte`.
5. **3-Step Guided Onboarding** — expands `EmptyDeck` First Steps to include **Video downloads (`yt-dlp` + `FFmpeg`)** alongside Browser Connection and Default Folder.
6. **Live Completion Sound & Quiet Hours (`22:00–07:00`)** — pure Web Audio API completion chime triggered on `completed` events while respecting Quiet Hours (`apps/desktop/src/lib/chime.ts`).
7. **Live Free Disk Space Readout (`get_disk_space`)** — least-privilege Tauri command probing the active download volume via `dm_platform::probe_volume` (no arbitrary WebView paths), rendered in `StatusBar.svelte` with low-space warning below 5 GiB.
8. **Offline SVG QR Code for Mobile Companion PWA** — zero-dependency ISO/IEC 18004 Byte-mode QR encoder (`apps/desktop/src/lib/qrSvg.ts`) rendering an inline `<svg>` QR code in `GeneralSettings.svelte`.
9. **Inline Quick-Filter Smart Chips** — `Video`, `Archives`, `Software`, `Documents`, `Audio`, `Today`, and `Large > 100 MB` chips plus Recent Clipboard Links tray in `App.svelte`.
