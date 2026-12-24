# Design: Everyday Use

Audience: maintainers and the Architect. This file explains why; the specs say what.

## 1. Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | The daemon asks the system for the folder: the known folder on Windows, `~/Downloads` on macOS, `user-dirs.dirs` on Linux. Without one it uses the old folder. | Users move this folder, for example to another drive. A service account has none. | `%USERPROFILE%\Downloads` as text: wrong after a move. |
| D-2 | With `--listen-remote` and no `--dest-dir`, the default stays inside the data folder. | That folder is also the root for remote callers. The personal folder of the user must not become reachable by an update. | The same folder for all. |
| D-3 | A saved setting that names the old default counts as "not chosen". | Older versions saved the folder together with any other setting. | Asking the user. |
| D-4 | The daemon writes the sentences for the user, and technical parts follow after "Details:". | All clients show the same reason, and the details stay in the inspector. | A table of texts in every client. |
| D-5 | `error_message` in the list is optional. | Older clients ignore it, and older daemons do not send it. | New error codes: an older connector cannot read them. |
| D-6 | Reading the list looks for the files of its complete downloads for at most 300 ms, and does not write. | A drive that sleeps must not hold the list back. | A watcher for every folder. |
| D-7 | The shell notifies when silent mode is on or the main window does not have the focus. | The window has its own messages. | A new setting: Windows has a switch for every program. |
| D-8 | On Windows the shell asks the system which window is in front. | WebView2 does not report that it loses the focus when its window is minimized. The first test build missed notifications for this reason. | The focus events of the window: they stay in use on macOS and Linux. |
| D-9 | A minimized window keeps its web view and gets fewer updates. | Users expect it in the taskbar. | Destroying it: the window seems to be gone. |

## 2. Security

- Double click uses the existing command `open_file`. It sends an id, never a path, and refuses files whose signature check failed. The Mark-of-the-Web stays, so Windows still warns before it starts a program from the internet.
- A dropped link only fills the "Add download" dialog. Nothing is loaded before the user confirms. Dropped files are refused.
- Notifications show the file name and the short reason, without the technical part, which can contain an address.

## 3. Known limits

- Notifications come from the desktop application. When it does not run, the daemon goes on without them.
- A minimized window uses more memory than a closed one.
