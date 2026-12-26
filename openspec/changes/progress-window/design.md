# Design: Progress Window

## When it opens

The window opens for a download when all of this is true:

1. The switch is on, and silent mode is off.
2. The user does not work in the main window, which shows the same.
3. The download was added less than 60 seconds ago, and after the user last closed the window. A download that waited for an hour in a queue does not open it.
4. The download is not an update of Downdeck itself.

If the save window has just been answered (also with `Esc` or with the X), condition 2 and 3 are not asked again for its downloads: the window follows.

A download that fails at once opens it as well, so that the user sees the reason. One from the browser without any data does not, because the browser takes it back.

While the window is open, each download that starts or goes on joins it. The window then comes above the others without the focus. A minimized one stays minimized.

## Why one window

A window for each download needs one web view each (about 60 MB) and covers the screen. In one window, one download is open and the others have a line with their state. The user chooses which one is open; otherwise it is the newest one that is not complete.

## No focus

`tao` keeps the wish "no focus" only while it creates a window. A later `show` or a change of "always on top" activates the window (`SW_SHOW`), which was seen in the real program. Therefore the window is created visible and at its place, and on Windows `dm_platform::raise_without_focus` puts it above the others with `SWP_NOACTIVATE`.

## Height

The page measures its content and asks for a height between 140 and 620 px. When there is no room below, the window grows upwards, so that its lower edge stays above the task bar.

## Traffic

Without a visible window the events come once a second, with only the progress window four times a second, with the main window ten times. The segments come only for the downloads that a window shows open.

## Messages of the system

They stay, because the window can be behind others. When the progress window is the one in front and holds the download, the message is left out.
