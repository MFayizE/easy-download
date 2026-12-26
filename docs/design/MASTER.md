# MASTER — Downdeck Design System

**Status:** in force since the OpenSpec change `product-redesign`. It replaces the document of Phase 2 and its amendments of Phase 8.
**Scope:** `apps/desktop` (Tauri WebView), `apps/web` (page of a server) and `apps/extension` (popup, settings, link page, welcome page, button on videos).
**Source of the brand:** Downdeck Brand Kit 1.0.0. The kit decides logo, colours, type and tone. This document decides how they become an interface.

> **Downdeck is a tool, not a website.** A person comes to add something, to see how far it is, and to fix what went wrong. Everything on the screen helps with one of these three, or it is not there.

---

## 0. The idea

The mark is three chevrons that come down on a base plate. The interface repeats it: downloads come in from the top and rest on **the deck**, one dark bar at the bottom of every window. The deck shows what the whole machine does: the speed, its last minute, the limit, the free space, and "Pause all". It is the only dark surface of the light theme and the only decoration of the product, and it has a job.

Around it the interface stays quiet:

- **One accent.** Cobalt means "this is the next step" or "this is in progress". Nothing else is cobalt.
- **Lines, not boxes.** Areas are parted by a hairline or by a slightly different ground. A card inside a card does not exist.
- **Weight, not size.** Manrope from 400 to 700 makes the order. Only an empty list has text larger than 15 px.
- **Words that say what happens.** "Needs a new link", not "AwaitingRefresh"; "Remove from list", not "Delete record".

### What was looked at

These products and texts were read as references. None is a template, and nothing of them is copied.

| Source | What it taught |
| :--- | :--- |
| Linear, [redesign of the interface](https://linear.app/now/how-we-redesigned-the-linear-ui) and [the latest refresh](https://linear.app/now/behind-the-latest-design-refresh) | Navigation must weigh less than content. Fewer icons, softer lines, calmer neutrals. |
| Nielsen Norman Group, [data tables](https://www.nngroup.com/articles/data-tables/) and [actions for many items](https://www.nngroup.com/videos/bulk-actions-design-guidelines/) | Frozen header, a side panel for one record so that the list stays in view, checkboxes with a bar for many. |
| Vercel, [interface guidelines](https://vercel.com/design/guidelines) | Visible focus, targets of 24 px or more, the message next to the field, undo before a question, never a disabled "Save" without a reason. |
| Downie, a video downloader for macOS | Pasting or dropping a link is the main way in. |

### What this system avoids

Gradients, blur, glass, glows, text in pills, a box around every section, headings larger than the content needs, an icon in front of every line, tiles with big numbers, illustrations as filling. `styles.test.ts` and `check-tokens.test.mjs` fail on the ones that a program can see.

---

## 1. Principles

1. **The list is the product.** Name, status, speed, time left. Everything else gives way: on a narrow window the other columns leave first (§5.4).
2. **One place for each thing.** The state filters are in the sidebar, the actions for a selection above the list, the details beside it, the whole machine on the deck. No action has three buttons.
3. **Undo before a question.** Removing from the list can be undone for 8 seconds. A question comes only before something that cannot be undone, such as deleting a file.
4. **The truth, also when it is unpleasant.** No progress without data from the daemon. A failed download says why in plain words and offers the step that helps. A switch shows the state that is stored, not the click.
5. **Keyboard and pointer are equal.** Each action has a key or is in the command palette.
6. **Calm.** Nothing moves by itself, except progress and the speed graph. Feedback takes 100 to 140 ms.
7. **The WebView has no rights.** It holds no tokens and no sockets. It asks the shell, and the shell checks.

---

## 2. Colour

Raw colours stand only in `src/styles/tokens.css`. The desktop app and the web page use the same file; the extension has a part of it with the same values (`npm run tokens:parity`). The chosen theme wins (`data-theme` on `<html>`), otherwise the system decides.

| Token | Light | Dark | Use |
| :--- | :--- | :--- | :--- |
| `--bg-app` | `#f5f8ff` | `#0b1220` | Window, sidebar, top bar |
| `--bg-surface` | `#ffffff` | `#111b2e` | List, details, dialogs, fields |
| `--bg-subtle` | `#ecf1fa` | `#1a2740` | Quiet buttons, tags, tracks |
| `--bg-hover` | `#eff5ff` | `#18253d` | Row or entry under the pointer |
| `--bg-selected` | `#dfeaff` | `#1b3560` | Selected row, current view |
| `--line-hairline` | `#e2e9f5` | `#1f2d47` | Parts areas. Decoration, no meaning |
| `--line-control` | `#8391ad` | `#617599` | Outline of something to type in or to tick, at least 3:1 |
| `--line-strong` | `#73839e` | `#6c80a1` | Outline of the segment map |
| `--text-primary` | `#0b1220` | `#f1f5fd` | Names, values, titles |
| `--text-secondary` | `#33415c` | `#c3d2ec` | Labels, entries of the sidebar |
| `--text-muted` | `#52607a` | `#9aaec9` | Hints, second lines, column titles |
| `--accent` | `#1f5fd1` | `#6ea4ff` | Primary button, progress, selected tab, focus |
| `--accent-hover` | `#184db0` | `#8ab6ff` | Primary button under the pointer |
| `--accent-subtle` | `#e6f0ff` | `#162b4d` | Ground of a chosen filter |
| `--status-success` | `#0f7050` | `#3dd69f` | Completed, valid, connected |
| `--status-warning` | `#945700` | `#f0b43a` | Needs a new link, file missing, little space |
| `--status-danger` | `#bd2f25` | `#ff7b72` | Failed, delete |
| `--status-info` | `#184db0` | `#6cc0ff` | Neutral messages |
| `--deck-bg` | `#0b1220` | `#1a2740` | The deck |
| `--deck-text`, `--deck-muted` | `#f1f5fd`, `#9aaec9` | `#f1f5fd`, `#a9bbd4` | Text on the deck |
| `--deck-accent` | `#6ea4ff` | `#6ea4ff` | Graph and primary button on the deck |

- Cobalt `#1F5FD1`, its hover `#184DB0`, Ink Slate `#0B1220`, Pale Blue `#E6F0FF`, slate and muted slate are the values of the brand kit. The status colours are darker than in the kit, because the kit's own reach less than 4.5:1 as text on white.
- `check-tokens.test.mjs` computes 30 pairs in both themes: text needs 4.5:1, lines, focus and graph 3:1.
- **Colour is never the only sign.** Each status has an icon and a word.
- **Forced colours:** all grounds become system colours, and a surface that differed only by its ground gets a line.
- Shadows exist only for what floats: `--shadow-popover` for menus, `--shadow-dialog` for dialogs.

---

## 3. Type and numbers

`Manrope` (400 to 800, OFL-1.1) is a local Latin subset with `font-display: swap`; the system font follows. The extension brings the same file in its own package. Nothing is loaded from the network.

| Token | Size | Use |
| :--- | :--- | :--- |
| `--fs-xs` | 11.5 px | Second lines, column titles, hints, tags |
| `--fs-sm` | 12.5 px | Rows, buttons, fields, sidebar |
| `--fs-md` | 13 px | Body text, titles of a section |
| `--fs-lg` | 15 px | Title of a view, a dialog or the details |
| `--fs-xl` | 20 px | Title of the empty list, sign-in |

- Weights: 400 text, 500 values and fields, 600 names and buttons, 700 titles.
- **Numbers** use Manrope with `tabular-nums` and stand on the right, so that they can be compared from row to row. The monospace stack (`JetBrains Mono` if installed) is only for text that is copied or compared letter by letter: checksums, addresses, paths, commands.
- Sentence case everywhere. No capitals for emphasis.
- **Formats** (`format.ts`): sizes as `214.3 MiB`, speeds as `112.0 MB/s`, time as `4s`, `2m 05s`, `1h 12m`, unknown values as nothing or `—`.

---

## 4. Space, size, shape

| Token | Value | Use |
| :--- | :--- | :--- |
| `--sp-1` … `--sp-6` | 4, 8, 12, 16, 24, 32 px | All distances |
| `--control-h`, `--control-h-small` | 30, 26 px | Buttons and fields; 40 and 36 px on touch screens |
| `--row-h` | 46 px, compact 34 px | A row of the list, with or without its second line |
| `--topbar-h`, `--viewbar-h`, `--header-h`, `--deck-h` | 52, 44, 30, 52 px | The four fixed bars |
| `--sidebar-w`, `--sidebar-rail-w` | 208, 52 px | Sidebar, wide and narrow |
| `--panel-w` | 372 px | Details beside the list |
| `--radius-sm`, `--radius-md`, `--radius-lg` | 4, 6, 10 px | Marks and tags; controls and rows; what floats |

- The window opens at `1100 × 680` and works from `720 × 480` on. The window never scrolls sideways.
- Icons are 16 or 20 px, nothing else (§5.11).
- The row height is exact and includes its hairline, because the virtual list computes with it.

---

## 5. Layout and components

```text
┌──────────────┬───────────────────────────────────────────────────────────────┐
│ ▼ Downdeck   │ [ Search, or paste a link to download        ]  Ctrl+K [+ Add]│ top bar
│              ├──────────────────────────────────────────┬────────────────────┤
│ All       10 │ All downloads 10       Any time  Any size│ ubuntu.iso       × │ view bar
│ Downloading 3├──────────────────────────────────────────┤ ▬▬▬▬▬▬───────  43% │
│ Queued     1 │ ☐ Name            Status     Speed  Left │ [Pause] [Cancel] … │ details
│ Paused     1 │ ☐ ubuntu.iso      ▬▬▬── 43%  12 MB/s 1m  │ Overview Segments  │
│ …            │   downloads.example.com                  │                    │
│ Types        │ ☐ …                                      │                    │
│ Settings     │                                          │                    │
├──────────────┴──────────────────────────────────────────┴────────────────────┤
│ ╱╲▁ 24.8 MB/s   3 downloading, 1 queued     200 GiB free  When done…  Pause all│ the deck
└──────────────────────────────────────────────────────────────────────────────┘
```

### 5.1 Sidebar and top bar
- **Views:** All downloads, Downloading, Queued, Paused, Completed, Failed. "Needs a new link" and "Cancelled" appear only while there is something in them. Counts come from the daemon, never from the loaded rows.
- **Types:** the categories that exist in the list, one at a time; a second click clears the choice.
- "Settings" and "Collapse sidebar" stand at the bottom. `Ctrl+B` makes it a rail of icons with names as titles.
- **Top bar:** one field that searches and also takes a link; `Enter` on a link opens "Add download" with it. `Ctrl+K` opens the palette. "Add" is the one primary button.
- A lost connection to the daemon shows one line below the top bar with "Try again". It comes within 2 seconds.

### 5.2 The deck
- From left to right: graph of the last minute (one point for each second, growing from the right), speed, limit; what is running; free space of the download folder; what happens when all is done; "Resume all" and "Pause all".
- The speed is a button that opens the speed limits. The words "by schedule" or "busy connection" say who set a limit.
- A command that would do nothing is not shown. Below 900 px the commands become icons.
- Beside the free space stand two small counts with marks: browsers that are connected, and helper programs that are ready. The first opens "Browser and video", the second the list of helpers. The word is there as well as the colour.
- The web page has the same bar without the space and the power action. The popup and the link page of the extension end with it as well; on the link page it holds the number of selected links and the primary button.

### 5.3 View bar
- Title and count on the left; "Any time" and "Any size" on the right. These two filters are asked from the daemon, so they cover the whole list and not only the loaded rows.
- With a selection the bar changes in place to "2 selected" with the actions that fit all of them. The height stays, so that the list does not jump. `Esc` clears the selection.

### 5.4 The list
- Rows of one height, and only those in view plus 10 on each side are in the document (`rowWindow.ts`; the web page uses `@tanstack/svelte-virtual`); pages of 500 rows in a cache of at most three view heights.
- **Name** has the file icon and a second line: the site, or the reason when something is wrong. **Status** is one column: a bar with percent while it runs, otherwise icon and word. Speed, time left, size and added follow; type, protocol and folder can be switched on.
- When the window is too narrow, columns go in this order: folder, type, protocol, added, time left, size, speed. Name and status stay. The saved choice does not change.
- **Actions** come from one list (`commandsFor` in `rowActions.ts`) for the menu, the bar and the details: the same words and the same rules everywhere. "Extract…" is there only for archives, "Convert or cut…" only for complete video and sound files.
- Work after a download, such as extracting, shows in the status column like a download: a word, a percent and "Stop".
- A click selects, a click on the checkbox adds, `Shift` takes a range, `Ctrl+A` all that match the filter. Double click or `Enter` opens a complete file, and otherwise the details.
- `role="grid"` with the full number of rows; the focused row is announced; one polite live region.
- **Empty:** a list without any download shows the base plate of the mark, one sentence and one button, and below it the first steps that are still open (browser, folder, video sites). A filter without a result shows one sentence.

### 5.5 Silent mode and messages
- In silent mode no window is raised or focused, none asks for a folder, and none shows the progress. Results come only as notifications of the system, at most one in 2 seconds, with "12 downloads completed" for many.
- In the window, messages stand above the deck: at most three, 5 seconds, `Esc` closes them. "Undo" stays 8 seconds.
- The sound at the end of a download is off by default and keeps to the quiet hours.

### 5.6 Small windows
- **Drop basket:** `280 × 184`, always on top, accepts links and text, shows the last five downloads. It exists only while it is switched on.
- **Save window:** `460 × 330`, asks for the name and folder of a download from the browser while it already loads. For an archive it is `460 × 396` and also has "Extract" with a field for the password. A drive without enough space is refused here, with the needed and the free space. The answer is visible without scrolling. Its close button and `Esc` mean "Cancel download": the file is not wanted, and no row stays in the list.
- **Progress window:** 460 px wide, as high as its content (140 to 620 px), at the lower right until the user moves it. One window for all new downloads: one of them is open, the others are one line each. It opens when a download starts while the user works in another program, after the save window, and never takes the focus.
  - The bar is the file itself: each connection fills its own part, with a line where it writes. The table of the connections is behind "8 connections". The words under the bar say when a pause would start the download again from 0.
  - The title and the bar in the task bar tell the percent, "Paused", "Stopped" or "Complete", so that the window is useful when it is minimized.
  - "Close when done" and "Do not show again" stand above the deck. The second one has "Undo", and Settings has the same switch. Closing the window never stops a download.

### 5.7 Details
- Beside the list from 1180 px on, below it under 960 px, and between the two where the user puts them. `Ctrl+I`, `Enter` or the button in the view bar.
- Head: name, bar, numbers, and at most three buttons plus "More". The first button is the next step for this state.
- When something is wrong, a card names the reason and the step that helps: a new link, a folder with space, a new try.
- **Overview:** why it is slow, where it comes from, where it goes; "Technical details" and "Receipt" are closed. **Segments:** the map and a table with the same data. **Peers:** torrents only. **Log.**

### 5.8 Dialogs
- Head and foot stay, only the content scrolls, so that the answer is always in view. The primary button is on the right, "Cancel" beside it.
- Focus starts on the first field, or on the harmless answer of a question. Tab stays inside, `Esc` closes, and the focus goes back.
- **Add download:** one field for links, a magnet link or a `curl` command. The dialog says what it recognised. `part[01-24].rar` stands for 24 links. Everything rare is under "Advanced".

### 5.9 Settings
- Seven sections: General, Speed and network, Rules and automation, Browser and video, Security, Other computers, About. A search finds each setting, also by other words; the command palette finds them too.
- One setting is one row: name and one sentence on the left, the control on the right. Sections are parted by a hairline.
- **A switch acts at once. A checkbox belongs to a form with "Save".** The two never mix.
- A saved secret is never shown again.

### 5.10 Command palette
- `Ctrl+K`: commands first, then every setting; `/` searches all downloads; a link is added at once. At most one icon in a line. The line under the field shows the focus.

### 5.11 Controls and icons
- `controls.css` is the same file in all three packages.
- **Buttons** have a ground and no outline, so that a row of buttons does not become a row of boxes. One filled cobalt button for each surface. Red text for what removes, red ground only in the question itself. The label stays while a button works.
- **Fields** have an outline of 3:1 and a label above them. The label never lies in the field. The message about a wrong value stands below it, and "Save" is not disabled because of it.
- **Focus:** 2 px of `--focus-ring` on every control. Under a field of a dialog that has only this field, a line of the same colour.
- **Selects** use `appearance: base-select` where the browser has it, otherwise the list of the system.
- **Icons:** one inline set on a 24 × 24 grid, `currentColor`, round ends, 1.75 px lines at 20 px and 2.25 at 16 px. No emoji, no text characters as icons, no other company's mark.

### 5.12 Web page (`apps/web`)
- The same tokens, controls, dialogs, table order and words as the desktop app, for one server. Sign-in with a key; the page never stores it.
- Below 720 px: the views become a strip that scrolls sideways, a row has two lines (64 px), the details are a sheet from below, "More" holds the settings, the theme and "Sign out". Controls are at least 40 px high (36 px for small ones), also with a coarse pointer.
- A key that may only read sees "view only" and no command.

### 5.13 Browser extension (`apps/extension`)
- **Popup, 348 px:** connection, what needs attention, videos on this page, the switches, the deck. When the application does not answer, the popup says what to do, not which command to type.
- **Settings and link page** have the layout of the desktop settings and list.
- **Button on videos:** lives in a closed shadow root and needs no file from the page. It is small, it stays away from the controls of the player, and "Hide on this site" is in its menu.

### 5.14 Start screen and installers
- **Start screen,** once, over the whole window: the ink panel with the mark and two counts on the left, the browsers and the helpers on the right. The counts change while the user works on them. "Start using Downdeck" is always there and has the focus, and the box "Start with the computer" is always there beside it.
- **Windows installer:** ink panel with the mark and the plate lines on the first and the last page, the mark in the head of the others, `--bg-app` as the ground, cobalt for the progress, Manrope for the titles, Segoe UI for the text. With a contrast theme the installer keeps the colours of Windows.
- **MSI and disk image:** the same pictures, as far as the format allows them. All pictures come from `scripts/installer-art.mjs`.
- A question about programs of others names purpose, publisher, licence and size. The installer has no tick in advance; the start screen has a button that names the size.

---

## 6. Motion

| What | Property | Time |
| :--- | :--- | :--- |
| Ground of a button, outline of a field | colour | `--t-fast`, 100 ms |
| Switch, arrow of a disclosure, dialog | transform, opacity | `--t-ui`, 140 ms |
| Progress | `transform: scaleX()` | with the data |
| Row under the pointer, menu, details | — | at once |

All of it is CSS. With `prefers-reduced-motion` every time is 0. There is no bounce, no shimmer and no endless animation.

---

## 7. Accessibility and keys

- WCAG 2.2 AA is the goal. `e2e/smoke.mjs` measures focus rings, the focus order in dialogs, cut text, contrast in forced colours and reduced motion in the real page.
- Landmarks: `nav`, `main`, `aside` for the details, `footer` for the deck. Each button without text has a name.
- Targets are at least 24 × 24 px, on touch screens 36 px or more. Whatever can be dragged has another way too.
- Keys (`⌘` on macOS): `Ctrl+N` add · `Ctrl+V` add the link in the clipboard · `Ctrl+F` search · `Ctrl+K` palette · `Ctrl+I` details · `Ctrl+B` sidebar · `Ctrl+,` settings · `Ctrl+Shift+P` / `Ctrl+Shift+R` pause / resume all · `F1` all keys. In the list: arrows, `Home`, `End`, `PgUp`, `PgDn`, `Space` pause or resume, `Enter`, `Ctrl+C` copy links, `Shift+F10` menu, `Delete` remove from the list, `Shift+Delete` delete the file after a question.

---

## 8. Budgets

| Budget | Limit | Check |
| :--- | :--- | :--- |
| Desktop, each window with all that it loads, and web, JS / CSS gzip | 120 KB / 20 KB each | `npm run size` |
| Web, all files | 400 KB | `npm run size` |
| Extension zip / popup JS gzip | 250 KB / 40 KB | `npm run security` |
| Font file | 40,000 B | `npm run size` |
| Rows in the document | 40 | component test |
| Scrolling 50,000 rows | 60 fps (p95 ≤ 16.7 ms) | measured on the packaged app |
| Handling 50 progress items | < 4 ms for each frame | unit test |
| Memory, window open / in the tray | < 180 MB / < 40 MB | measured on the packaged app |

Runtime dependencies: only `@tauri-apps/api` in the desktop app, only `@tanstack/svelte-virtual` in the web page.

---

## 9. Not part of the design

Marketing pages, carousels, avatars, badges for achievements, themes to download, an own title bar, vibrancy, remote fonts, telemetry, advertising.
