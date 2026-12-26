# Design: Kept Promises

## Update on Windows

1. The installer closes the application, as Tauri does it already, but before the next step, so that nothing starts the background program again.
2. It runs `downdeck-daemon.exe --stop` of the old installation. That program asks the running one to end and waits up to 15 s. Version 0.1.0 does not know the option and answers with an error at once.
3. A program file that is still in use is renamed, which Windows allows, and is deleted at the next start of Downdeck or at the next update. So nothing has to be killed: a copy to a new name also works while the browser holds the connector.
4. The uninstaller does the same, but ends what is still running from the folder, because the folder has to go.

## Which background program is outdated

`GET /v1/health` says `daemon_version` and, new, `replaced`: the program file is not the one that was started (size or time differ). The application starts the new one when the version is lower than its own, or when `replaced` is true. A higher version is left alone.

It waits while a running download would have to begin again. For this the answer says `can_restart`. A program that is too old to say it is replaced only when nothing runs. The application looks again every minute.

A background program that somebody started by hand with own options (`--foreground`, `--dest-dir`, `--listen-remote`) says `can_restart: false` always, because the application would start it without them.

## Speed limit of one download

`BandwidthPacer::within` puts limits into each other. Each download with a limit gets its own, inside the one of its queue, inside the one for all. `POST /v1/downloads/{id}/resume` gets `max_bps`: like `queue`, it changes a download without starting it again. `0` takes the limit away. The values are stored as one list, `own_limits_v1`, and are part of the row.

SFTP, FTP, Metalink and torrents had no limit at all, not even the one for everything. They get the same one. Videos come through `yt-dlp`, which has its own network code, but it already goes through the guard proxy of the daemon; the limit counts there.

## Plain FTP

The permission goes from the request to the job, and into the stored description for a restart. Without it, the error stays the same. The application asks in the window for new downloads, once per download, and never remembers it for a server.
