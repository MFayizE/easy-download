# Design: Reliable Downloads

Audience: maintainers and the Architect. This file explains why; the specs say what.

## 1. Context

The transfer code itself was correct: checkpoints, block hashes and the atomic rename worked in every test. The faults were around it, where a download starts, stops and starts again.

## 2. Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | The daemon chooses a free name before the transfer starts, under one lock, and stores it at once. | The user sees the final name from the beginning, and recovery needs no new rule. | Partial files named after the download id: it changes the `.ddpart` rule, recovery and every open download. |
| D-2 | A partial file counts as used when another unfinished download has chosen it and either runs or has the file on disk. | Rows that only wait have chosen nothing yet. | A list in memory: it is empty after a restart. |
| D-3 | Before a new transfer, the daemon deletes a partial file that no download uses. | Without a known length, its old end would become part of the new file. | Truncating it when it is opened: a resumed download opens it in the same place. |
| D-4 | Cancel refuses a complete download with `409`. | The state would say that there is no file while there is one. | Treating every cancelled download with a file as the owner of it: the file could be someone else's. |
| D-5 | A download that tries again is `Queued` with an error code. | Pause, cancel, "Pause all" and a restart already handle waiting downloads. No new state reaches older clients. | A new state or field: an older connector cannot read an unknown state. |
| D-6 | New tries end after about four hours without progress, after five for an address that never answered, and after five for a file that starts from zero each time. | A wrong address should not wait for hours, and a large file must not be loaded fifty times. | Trying forever. |
| D-7 | What a shutdown interrupted is a list in the settings table. After a crash, recovery already knows it. | `Paused` alone does not say who paused. | A new column: it needs a migration. |
| D-8 | With an active VPN kill switch and no VPN, interrupted downloads wait for the VPN. | They would all fail within seconds after a start. | Starting them anyway. |
| D-9 | An answer is a web page only when the header and its first bytes say so, no file name was sent with it, and the name does not end in `.html` or a similar ending. | Some servers call every file `text/html`. | Trusting the header alone. |

## 3. Security

- The check in D-9 sends the same request as the download, through the same transport with the same address rules, and reads at most 1 MiB.
- New tries repeat the complete address check, so a name that now points to a private address is refused.
- The name of a download is stored. It is no secret and is already in the row.
- A remote caller gets no new right: folders are checked as before.

## 4. Known limits

- Direct FTP and SFTP downloads cannot take another name. A second one with the same name is refused while the first is unfinished.
- Files inside a torrent or a Metalink are checked piece by piece, so a shared name ends in a failure and not in a damaged file.
