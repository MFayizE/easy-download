# Design: Setup and Browser Connection

Audience: maintainers and the Architect. This file explains why; the specs say what.

## 1. Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | The connector notes the time when a browser starts it for an allowed extension. | This is the only proof that all parts work together. It needs no daemon. | A field in `hello`: older connectors refuse unknown fields. |
| D-2 | The note is a file `last-contact-<browser>` beside the registered connector. The time of the file is the value. | Every browser starts its own connector, so one file for all would need a lock. | A table of the daemon: the daemon may not run. |
| D-3 | The connector finds the browser by its parent processes, on Windows up to three levels. | The extension only says "chrome" or "firefox", and Chrome on Windows can start the connector through `cmd.exe`. | The user agent: it needs a new protocol field. |
| D-4 | Usual folders tell which browsers are on the computer. | It needs no registry access outside of `HKCU`. A browser in another folder is in the folded list and can still be connected. | `App Paths` in `HKLM`. |
| D-5 | Without a store ID in the build, Chromium browsers show "Not available yet". | Connecting would do nothing. | A warning after connecting. |
| D-6 | The main window looks for a working browser at its start, when it gets the focus, and every 15 s while the first steps are in view. It stops as soon as one works. | The user comes back from the browser at that moment. After a start, the extension makes contact seconds later, without a new focus. | Only the focus: the installed application kept showing a step that was done. |
| D-7 | A right click and LinkGrabber start Downdeck at any time. Captured downloads and the button on videos keep the limit of one start per minute, and only while capture is on. | The user has asked for this very download from a menu of the browser. | The same limit for all: a second right click would fail. |

## 2. Security

- The parent process is a hint for the display. It does not decide who may talk to the connector. The check of the caller stays as it is and comes first.
- The note contains no address, no name of a file and no ID. It stays on the computer and goes away with "Disconnect".
- The web view gets only display strings, names of browsers and a time.

## 3. Known limits

- The time says when the extension was last there. A removed extension is noticed only because the time gets old.
- Other Chromium browsers, such as Vivaldi, leave no note.
- On macOS and Linux only the direct parent is looked at.
