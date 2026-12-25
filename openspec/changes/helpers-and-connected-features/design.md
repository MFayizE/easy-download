# Design: Helpers, First Start and Connected Features

Audience: maintainers and the Architect. The specs say what; this file says why.

## Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | The installer notes the ticks in the registry. Downdeck loads the programs at its first start and deletes the note. | One place downloads, checks and pins programs: the daemon. An installer that loads files would need the same checks again, and could not go on after a lost connection. | Loading in the installer; bundling (licences, and the limit of 20 MB). |
| D-2 | One tick for `yt-dlp` with Deno, one for `FFmpeg`. | The user chooses what works afterwards, not which program does it. | Three ticks. |
| D-3 | Only the NSIS installer asks. The start screen asks everywhere else, and after a silent installation. | A disk image and the Linux packages have no pages, and the MSI has no hook for one without a copy of its template. | A second program for the setup. |
| D-4 | `FFmpeg` is one named build with its SHA-256 in the source code. | The builder replaces its daily files. The builds of the last day of a month stay for two years, and a digest in the code cannot be changed from outside. | "The newest build", checked only against a list from the same place. |
| D-5 | The shared LGPL variant, kept as one folder. | It has half the size of the single program. Every file in the folder is pinned, because the program loads them. | The static build, 160 MB. |
| D-6 | MP4 uses the first of `libx264`, `libopenh264`, `h264_videotoolbox` and `h264_mf` that the installed program has, and copies what fits already. | The LGPL build has no `libx264`. | A GPL build for everybody. |
| D-7 | A choice for one archive stands above the setting for all. | The person looks at this archive now. | Asking each time. |
| D-8 | The password of one archive stays in memory. After a restart Downdeck asks again. | A plan is stored in the database, and a secret must not be. | The keychain: an entry for each download, which nobody removes. |
| D-9 | Each archive is extracted into a new folder with its name. | Files of two archives do not mix, and nothing is replaced. | The folder of the archive, as before. |
| D-10 | A download that a queue stops goes back in the line and is not "Paused". | It goes on by itself when the hours of the queue begin. "Paused" means that the user has to do something. | A new state. |
| D-11 | The watch folder must not be a folder for downloads. | Any website can put a file there, and it must not start more downloads with it. | A warning. |
| D-12 | The link page opens each further page in a tab in the background and closes it. | The extension has no right to load from the network by itself (`connect-src 'none'`), and the page looks as it does for the user, signed in. | `fetch` in the extension. |
| D-13 | The access to the website is asked for in the click and given back afterwards, unless it was there before. | The extension keeps only what it needs now. | Access to all websites. |
| D-14 | The actions of a row come from one list (`commandsFor`) for the menu, the bar and the details. | The three had different words and different rules for the same action. | Three lists. |

## Size of the interface

The new screens put the scripts of the desktop app 1.7 KB above the limit of 120 KB. The limit stays. Svelte builds its fragments from a tree instead of HTML text (`fragments: "tree"`), the classes for scoped styles are shorter, and code without a caller is gone. Result: 119.0 KB of script and 12.1 KB of CSS, gzip.

## Risks

- **The build of `FFmpeg` goes away.** Then the installation fails with a message, and everything else works. A new version of Downdeck names a new build.
- **A website shows the same page for every number.** The link page stops at the first page without a new link, and after 50 pages in any case.
