# Design: Browser Capture Without Setup

> **Status:** DRAFT for the Architect. The code exists and is tested, but nothing is committed or pushed.

## 1. Context

Capture was built around a permission that the user had to find and grant. Without it nothing happened, and with it a file could be loaded twice. The causes were measured in Edge with a separate profile:

| Finding | Cause |
| :--- | :--- |
| Two copies of a file | The browser copy was never paused: `canResume` is true in Chromium only for a download that is already paused. The daemon reported received bytes only after a full block or `2 s`, so both programs loaded for seconds. |
| Capture still off after the grant | Edge delivers no `webRequest` event to an extension that got `webRequest` by a click until the browser restarts. |
| No window | The desktop application did not ask, and nothing started it. |
| Connector processes left behind | The task for live events kept the output channel open. |

## 2. Decisions

| ID | Decision | Rejected |
| :--- | :--- | :--- |
| `D-1` | Capture needs no question. `webRequest` becomes a required permission; it shows no install warning of its own. | A question at the first download. |
| `D-2` | Without knowledge of the request, the file decides: the connector compares size and type, and only `matches: "yes"` is committed. A `POST` export differs from what `GET` returns, so it stays with the browser. | Taking every download over; asking the user each time. |
| `D-3` | In Chromium the extension holds the download in `downloads.onDeterminingFilename` and pauses it. Taken downloads never appear in the browser. Chromium waits at most `15 s`; the longest hand-off is `3 s + 5 s + 3 s` plus polling and ends before that, or the browser goes on by itself. | `downloads.onCreated`, which shows the browser's own download first. |
| `D-4` | A late or lost answer is resolved by `abort_handoff`: `not_abortable` proves the commit. | Guessing, which is how a second copy could still appear on a busy computer. |
| `D-5` | The save window opens after the transfer has begun. The answer moves the file; it never holds the transfer up. | A question before the transfer, as other download managers do: one-time links expire, and time is lost. |
| `D-6` | `relink` gets `move_file` instead of a new route, so `POLICY_ROWS` stays at 72. Remote callers are refused. | A new route. |
| `D-7` | The connector starts the application at the first download of a browser session, in the tray. | Starting it with Windows; starting it at every download, which would bring it back after the user quits it. |
| `D-8` | The button on videos is on from the start. `<all_urls>` is a required host permission (decision of the owner, 2026-12-25), and the browser warns about it at installation. The script is registered at run time, so that the switch can take it out. The manifest still has no `content_scripts`. | An optional grant, as first built: the button stayed off until the user found the switch. A declared content script, which cannot be switched off. |
| `D-9` | The button runs site-agnostically (including YouTube and Vimeo) as an IDM-style thin bridge: the extension renders an in-page quality dropdown and delegates MSE/page-fed videos without HLS/DASH manifests to the local daemon's verified `yt-dlp` sidecar via `inspect_media` / `enqueue_media`. | Sniffing `googlevideo.com` / `vimeocdn.com` adaptive byte-range chunks in the extension, which breaks on SABR and produces muted track-split fragments. |
| `D-10` | At its start the application refreshes the connector copy of its own installation. | Asking the user to connect the browsers again after each update; nobody would know why capture got worse. |

## 3. Dependencies

No crate, feature flag or npm runtime dependency changes. The pinned features of `quinn`, `hyper-rustls` and `rusqlite` in `openspec/config.yaml` stay as they are. The save window moves a file only after the row is `Completed`, so `computed_blake3` is stored before the first rename as before.

## 4. Security

- **Web page to extension.** The script on videos runs in an isolated world with a closed shadow root inside a Top-Layer popover. It can send four message types (`video_offer`, `video_qualities`, `video_save`, `video_mute_host`), with an HTTP(S) address or none and strictly validated quality choice fields (no leading `-`, no control chars). The background page checks the sender, the address, the switch and the grant again. A page that controls its own renderer could therefore start a download of an address of its choice in Downdeck; it can already start one in the browser.
- **Save window.** It has its own capability file with two event permissions and four commands. It sends no path: folders are named as an index of a list that Rust keeps. The gate refuses the commands for every other window.
- **Moving.** The daemon accepts an absolute path from local callers only, never overwrites a file, and keeps the origin mark, also when it copies to another volume.
- **Starting programs.** The connector starts only `downdeck-desktop` from the folder of the daemon that the checked `downdeck-native-host.json` names.

## 5. Known limits

- A download without a size stays with the browser until the user allows access to sites.
- Firefox shows its own download for a moment, because it has no event before the file name is settled.
- The folder picker is the one of the system and cannot be tested automatically.
