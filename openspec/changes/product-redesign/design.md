# Design: Product Redesign

Audience: maintainers and the Architect. This file explains why; the specs say what, and `docs/design/MASTER.md` describes the system.

## 1. What the audit found

Every screen of the three packages was looked at in both themes and in several widths, and each control was followed to the code that it starts.

| Found | Effect | Now |
| --- | --- | --- |
| Named queues existed only in the window | The user made a queue, and nothing followed it | Removed. The library part stays, as an open task of Phase 9 |
| "Auto-sort by category" was saved and never read | A switch without a function | Removed. Rules do this work |
| "Pause while a program is in full screen" (Phase 2) had no code in the daemon | A switch without a function | Removed |
| Chips such as "Software" used categories that do not exist | Always an empty list | The sidebar shows the categories that exist |
| "Today" and "Large" looked at loaded rows only | Downloads were missing from the answer | Filters of the daemon |
| The QR code named an address on this computer | No phone could open it | It belongs to a saved computer |
| "New link" was not offered for failed downloads | The step that helps was missing | Offered for HTTP 401, 403, 404 and 410 |
| The buttons of the add dialog were below the edge of the window | Adding was not possible in a small window | Head and foot of each dialog stay |
| Status, reason and bar shared one narrow cell | Cut text | One status column; the reason is in the second line |
| Rules with a size could not be saved | An error without a reason | Repaired |
| A clicked row took the keyboard focus with it when it was scrolled away | The arrow keys did nothing any more | The list itself holds the focus, in the desktop app and in the web page |
| The counts of the web page were old until a download ended | Wrong numbers | They follow each event |
| "DNS and VPN" expected a list that the daemon leaves out when it is empty | The section did not load with the default settings | The field is optional, and the test data answers like the daemon |
| The free space was read before the daemon answered | For a moment, the number of another drive | It is read when the connection is there, and never guessed |
| A filter or a search hid the list while details were open | The list had no height | Open details keep their place, and close when their download is removed |
| The extension saved its list of videos after each new address, also without a video | A newer list could be overwritten | It saves only a change |
| A download from a server without ranges sent no progress at all | 0 B and no speed until the end | It reports its progress every 500 ms |
| The events counted whole blocks of 1 MiB for each connection only | 0 % for up to a minute on a slow line, and a bar that went back | Events, list and details have the same live count. What is safe on the disk is still stored by whole blocks |
| A video sent its own speed as the total, and other downloads sent the average since their start | Two speeds for one download on one screen, and a total that jumped | One table of speeds, measured over the last 5 s |
| "Remove" in the web page moved when the state changed | A click could miss it | It has a fixed place |
| Cancelling a video on a slow disk removed its folder while the last write was still going on | A hidden folder stayed among the downloads | It is removed again after the end of the write, and at the next start |

## 2. Decisions

| # | Decision | Why | Rejected |
| --- | --- | --- | --- |
| D-1 | One dark bar at the bottom carries speed, limit, space and the commands for everything. | It is the base plate of the mark, it is there on every screen, and the numbers that change stand in one place. | A dashboard with tiles: it takes the place of the list. |
| D-2 | The bar above the list changes into the bar for the selection. | The actions are where the eyes are, and nothing jumps. | A floating bar: it covers rows. |
| D-3 | Rows of 46 px with a second line for the site or the reason; 34 px without it. | The question "why did it fail?" is answered in the list. | A column for the reason: empty in nearly every row. |
| D-4 | Details beside the list from 1180 px on. | One download can be read while the list stays in view. | A dialog. |
| D-5 | A switch acts at once, a checkbox waits for "Save". | The user sees which of the two it is before the click. | "Save" for everything: a change is easily lost. |
| D-6 | Manrope with tabular figures for numbers, monospace only for text to copy or compare. | One voice. Figures of equal width are enough to compare. | Monospace for all numbers: the list looked like a log. |
| D-7 | The extension contains the font of the brand (25 KB). | The popup is the part that people see most. | Fonts of the system, as before: three products with one name. |
| D-8 | Interfaces without a function are removed, tested library code stays with an open task. | An interface is a promise. The code is a start for a later change. | Deleting the code; or connecting all of it here, without a decision about how queues and folders shall work. |
| D-9 | Selects use `appearance: base-select`. | The list looks like the rest and stays a real select. A browser without it shows its own. | A select made by hand: keyboard and screen reader have to be made again. |
| D-10 | Shared files are copies with a check, as before. | ADR-029 and ADR-011 keep the packages apart. | A workspace package: another build step for a dozen files. |
| D-11 | The list of the desktop app calculates its visible rows itself (`rowWindow.ts`, 35 lines). | All rows have one height. The library for it was a sixth of the script, and the build was above the limit of 120 KB before this change. | A higher limit. |

## 3. Structure

- `apps/desktop/src/lib/components` has the folders `shell`, `list`, `details`, `dialogs` and `settings`. Each section of the settings is one component. Rows, switches and saved lists of the settings are components of their own (`SwitchRow`, `ChoiceRow`, `SavedList`, `SettingsForm`).
- Logic without markup is in modules with tests: filters, actions of a row, words for a state, commands of the palette, backup.
- `controls.css` holds every button, field, switch and select. Components contain only their own layout.
- `apps/web` and `apps/extension` use the same tokens, controls, icons and, for the web page, the same dialogs and formats. `npm run tokens:parity` compares them.
- Requests of the button on videos are handled in one module (`videoRequests.ts`), and the button is split into behaviour, view, place and style.

## 4. Measurements

Built files, gzip, before (`31965ba`) and after:

| Package | JS before | JS after | CSS before | CSS after |
| --- | --- | --- | --- | --- |
| Desktop, all windows (limit 120 KB / 20 KB) | 120.7 KB | 107.7 KB | 10.9 KB | 11.2 KB |
| Web page | 51.8 KB | 55.7 KB | 5.3 KB | 6.8 KB |

The extension zip has 117 KB, with the font (limit 250 KB).

Main window with 500 downloads in Chromium, 1200 × 760, median of 6 runs in turns on the same computer:

| Measurement | Before | After |
| --- | --- | --- |
| Until the first row | 169 ms | 157 ms |
| Nodes in the document | 8,089 | 2,946 |
| Memory of the script | 11.0 MB | 5.4 MB |
| Work for one update of 50 downloads | 3.3 ms | 2.8 ms |
| Scrolling through all rows, total work | 656 ms | 655 ms |
| Scrolling, p95 between two frames | 19 ms | 19 ms |

The p95 of both versions is above the goal of 16.7 ms, because this browser drew without a graphics card. The goal is measured on the packaged application (task 6.2).

## 5. Security

- No new permission, CSP source, dependency or route; one dependency less. The filters of the list are bound as parameters of the query, and unknown states are refused.
- `get_disk_space` still takes no path.
- The font of the extension is a file of its own package and is not in `web_accessible_resources`. The button on videos uses the fonts of the system, so that no page can load a file of the extension.

## 6. Sources

The products and texts that were read are named with their addresses in `docs/design/MASTER.md`, section 0.

## 7. Known limits

- Sorting by a column applies to the loaded rows when a list has more than 500 downloads.
- Without `appearance: base-select` the list of a select looks like the one of the system.
- The parts of Phase 9 without a caller (`phase-9-power-features`, section 7).
