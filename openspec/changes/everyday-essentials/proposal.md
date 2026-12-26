# Proposal: Everyday Essentials

> **Status:** in work since 2026-12-26 at the request of the owner. The Architect has not reviewed it yet. Baseline: commit `04fb69b`.

## Why

A comparison with other download managers on 2026-12-26 showed eight things that people expect and that Downdeck does not have, and three smaller ones.

## What Changes

1. **The computer stays awake** while something is loaded. The screen may go dark. Can be switched off.
2. **A link to a video page** can be put into the window for new downloads, and not only be taken from the browser. Downdeck shows the qualities, as in the browser.
3. **Downloads from the own network** (NAS, router) work in the application, when the user typed such an address.
4. **Sites that ask for a name and a password** (HTTP Basic and Digest). The application asks for them, keeps them in the password store of the system, and tries again.
5. **The order of the waiting downloads** can be changed: first, last, or by dragging. The number in the line is shown, and the order stays after a restart.
6. **A proxy** (HTTP, SOCKS5) in the settings, for everything that Downdeck loads.
7. **A log file** with a small, fixed maximum size and without secrets, and a button that opens its folder.
8. **A note about new versions.** Once a day the application looks at the list of releases on GitHub. It loads and installs nothing. Can be switched off.
9. **Download again,** for complete and failed downloads.
10. **Deleted files go to the recycle bin.**
11. **A key that lets the browser keep one download:** hold Alt while you click.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `daemon-ipc-and-cli`: new optional fields, log file, power request.
- `secure-http-transport`: answers to sites that ask for a login, a proxy for everything.
- `routing-scheduling-and-throttling`: order of the line.
- `post-download-automation`: recycle bin.
- `tauri-desktop-shell`: the new controls, the note about versions.
- `extension-download-capture`: the key.

## Impact

- **For the Architect:** (1) "No automatic look for updates" was a promise of the README. The owner asked for the note. It is one request to `api.github.com` per day, with no data about the user, and the README says so. (2) `dm-platform` gets new calls with `unsafe` on Windows: power request and recycle bin. (3) The vault gets two new kinds: logins of sites and the password of the proxy.
- **Routes, crates, npm dependencies, Content Security Policy, permissions of the extension:** unchanged.

## Non-Goals

- NTLM and Kerberos, automatic proxy scripts (PAC).
- An update that installs itself. For this the project needs a signing key of the owner.
