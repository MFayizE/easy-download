## ADDED Requirements

### Requirement: Phase 4 Desktop UI Controls and Rust-Only Clipboard Isolation
`ezdl-desktop` MUST surface Sidecar Manager (with GPL/LGPL disclosure), Post-Processing & Extraction Rules, **Preview in player** (ID-only), opt-in Rust-only Clipboard Monitor (`arboard 3.7.0`), and the session-scoped `60 s` cancelable post-queue Power Countdown while preserving core installers `< 20 MB` and zero `tauri-plugin-clipboard-manager` WebView capabilities.

#### Scenario: Core desktop installer stays under 20 MB without bundled media binaries
- **WHEN** `release.yml` builds installers on all 6 Tier-1 targets
- **THEN** every core desktop installer remains `< 20 MB` (`MIT OR Apache-2.0`) and contains zero bundled `FFmpeg`, `yt-dlp`, or `UnRAR` executables.

#### Scenario: Clipboard access remains strictly unreachable from WebView JavaScript
- **WHEN** `check-tauri-security.mjs` audits `capabilities/` and Rust commands
- **THEN** zero `tauri-plugin-clipboard-manager` permissions or clipboard-read IPC commands are exposed to WebView code.
