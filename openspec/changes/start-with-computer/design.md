# Design: Start with the Computer

| System | Entry | Off outside of Downdeck |
| :--- | :--- | :--- |
| Windows | value `Downdeck` in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` | first byte of the value in `Explorer\StartupApproved\Run` is odd (Task Manager, Settings) |
| macOS | `~/Library/LaunchAgents/io.github.mfayize.downdeck.plist` with `RunAtLoad` | the file is gone |
| Linux | `~/.config/autostart/io.github.mfayize.downdeck.desktop` | `Hidden=true` or `X-GNOME-Autostart-enabled=false` |

- **No own setting.** A copy of the state in the settings of Downdeck would be wrong as soon as the user changes it in the system.
- **AppImage:** the entry names the image, not the temporary folder that it runs from. The variables count only when the program really is in that folder.
- **macOS:** an app that still is in "Downloads" can run from a random folder of the system. The switch then says to move it to "Applications" first.
- **Portable mode:** no entry, because this version leaves nothing on the computer. The switch says so.
- **Builds for development** never correct the entry at the start, so that they do not take it from the installed application.
- **Known limit on macOS:** an entry that is turned off under "Login Items" of the system still shows as on in Downdeck, because the system has no file that tells it.
