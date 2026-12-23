# Security Policy

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Report vulnerabilities privately through **GitHub Private Vulnerability Reporting** on this repository (`Security` → `Report a vulnerability`), or contact the maintainers via GitHub. Include:
- Affected component (`downdeck-daemon`, `downdeck`, `downdeck-desktop`, `downdeck-native-host`, or `apps/extension`)
- Version / commit SHA and OS / architecture
- Minimal reproduction steps and expected vs actual behavior

We aim to acknowledge reports within **72 hours** and coordinate disclosure once a fix is verified and released.

## Supported Scope

- `crates/dm-*` (`downdeck-daemon`, `downdeck`, `downdeck-native-host`)
- `apps/desktop` (`downdeck-desktop` Tauri shell + Svelte frontend)
- `apps/extension` (Manifest V3 browser extension for Chromium and Firefox)
- `.github/workflows/` release & security gates

## Explicit Security Non-Goals

- Circumventing DRM, paywalls, or anti-bot / CAPTCHA gates
- OS/browser DLL injection or enterprise policy registry hacks
- Disabling or weakening default SSRF blocking, TLS certificate verification (`rustls` + `aws-lc-rs`), OS-ACL'd local IPC + bearer auth, or Mark-of-the-Web annotations

## Third-Party Agent Skills Note

Directories such as `.agents/skills/` and `.claude/skills/` contain development-time reference skills from upstream open-source repositories under their own licenses. They are **never** compiled into, bundled with, or executed by any Downdeck binary, desktop installer, or browser extension artifact.
