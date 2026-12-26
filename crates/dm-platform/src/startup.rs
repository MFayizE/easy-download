//! Starts a program when the user signs in to the computer: a value under the `Run` key on Windows, a
//! launch agent on macOS, a desktop file in the autostart folder on Linux. Always for this user only.

use std::path::{Path, PathBuf};

use crate::error::PlatformError;

/// The entry of one program. The system is the only place that knows whether it is on.
#[derive(Debug, Clone)]
pub struct StartupEntry {
    /// Reverse domain name, for the name of the file.
    pub id: &'static str,
    /// The name of the entry, and what the system shows.
    pub name: &'static str,
    pub program: PathBuf,
    pub argument: &'static str,
}

impl StartupEntry {
    /// `false` as well when the user has turned the entry off in the system.
    pub fn is_on(&self) -> Result<bool, PlatformError> {
        os::is_on(self, &os::place(self)?)
    }

    pub fn turn_on(&self) -> Result<(), PlatformError> {
        if self.program.to_string_lossy().contains(char::is_control) {
            return Err(PlatformError::InvalidInput(
                "the path of the program has a control character".to_owned(),
            ));
        }
        os::turn_on(self, &os::place(self)?)
    }

    pub fn turn_off(&self) -> Result<(), PlatformError> {
        os::turn_off(self, &os::place(self)?)
    }

    /// Corrects an entry that is on but names the program at an older place.
    pub fn keep_current(&self) -> Result<(), PlatformError> {
        let place = os::place(self)?;
        if os::is_on(self, &place)? && !os::is_current(self, &place)? {
            self.turn_on()?;
        }
        Ok(())
    }
}

/// The file to start for the program that runs now. An `AppImage` runs from a temporary folder, so
/// it is the image itself there.
pub fn this_program() -> std::io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    if cfg!(target_os = "linux") {
        let image = std::env::var_os("APPIMAGE").map(PathBuf::from);
        let mounted = std::env::var_os("APPDIR").map(PathBuf::from);
        return Ok(image_or_program(program, image, mounted.as_deref()));
    }
    Ok(program)
}

/// Another image can have started this program, and then the variables are about that one.
fn image_or_program(program: PathBuf, image: Option<PathBuf>, mounted: Option<&Path>) -> PathBuf {
    match (image, mounted) {
        (Some(image), Some(folder)) if program.starts_with(folder) => image,
        _ => program,
    }
}

#[cfg(windows)]
mod os {
    use super::{PlatformError, StartupEntry};
    use crate::windows::{hkcu_delete_value, hkcu_get_binary, hkcu_get_string, hkcu_set_string};

    /// Windows ignores longer entries.
    const MAX_COMMAND: usize = 260;

    pub struct Place {
        pub run: String,
        /// Where the Task Manager notes that the user has turned an entry off.
        pub approved: String,
    }

    #[allow(clippy::unnecessary_wraps)]
    pub fn place(_entry: &StartupEntry) -> Result<Place, PlatformError> {
        let root = "Software\\Microsoft\\Windows\\CurrentVersion";
        Ok(Place {
            run: format!("{root}\\Run"),
            approved: format!("{root}\\Explorer\\StartupApproved\\Run"),
        })
    }

    fn command(entry: &StartupEntry) -> String {
        format!("\"{}\" {}", entry.program.display(), entry.argument)
    }

    pub fn is_on(entry: &StartupEntry, place: &Place) -> Result<bool, PlatformError> {
        if hkcu_get_string(&place.run, entry.name)?.is_none() {
            return Ok(false);
        }
        // The lowest bit of the first byte means "off".
        let approved = hkcu_get_binary(&place.approved, entry.name)?;
        Ok(approved
            .and_then(|bytes| bytes.first().copied())
            .is_none_or(|first| first & 1 == 0))
    }

    pub fn is_current(entry: &StartupEntry, place: &Place) -> Result<bool, PlatformError> {
        let stored = hkcu_get_string(&place.run, entry.name)?;
        Ok(stored.is_some_and(|stored| stored == command(entry)))
    }

    pub fn turn_on(entry: &StartupEntry, place: &Place) -> Result<(), PlatformError> {
        let command = command(entry);
        if command.encode_utf16().count() > MAX_COMMAND {
            return Err(PlatformError::InvalidInput(
                "the path of the program is too long for the start list of Windows".to_owned(),
            ));
        }
        hkcu_delete_value(&place.approved, entry.name)?;
        hkcu_set_string(&place.run, entry.name, &command)
    }

    pub fn turn_off(entry: &StartupEntry, place: &Place) -> Result<(), PlatformError> {
        hkcu_delete_value(&place.run, entry.name)?;
        hkcu_delete_value(&place.approved, entry.name)?;
        Ok(())
    }
}

#[cfg(unix)]
mod os {
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};

    use super::{PlatformError, StartupEntry};

    pub fn place(entry: &StartupEntry) -> Result<PathBuf, PlatformError> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or_else(|| PlatformError::NotFound("the home folder".to_owned()))?;
        if cfg!(target_os = "macos") {
            return Ok(home.join(format!("Library/LaunchAgents/{}.plist", entry.id)));
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|config| config.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Ok(config.join(format!("autostart/{}.desktop", entry.id)))
    }

    fn text(entry: &StartupEntry) -> String {
        if cfg!(target_os = "macos") {
            super::launch_agent(entry)
        } else {
            super::desktop_file(entry)
        }
    }

    fn stored(file: &Path) -> Result<Option<String>, PlatformError> {
        match std::fs::read_to_string(file) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn is_on(_entry: &StartupEntry, file: &Path) -> Result<bool, PlatformError> {
        Ok(stored(file)?.is_some_and(|text| !super::is_switched_off(&text)))
    }

    pub fn is_current(entry: &StartupEntry, file: &Path) -> Result<bool, PlatformError> {
        Ok(stored(file)?.is_some_and(|stored| stored == text(entry)))
    }

    pub fn turn_on(entry: &StartupEntry, file: &Path) -> Result<(), PlatformError> {
        // macOS runs an app that was not moved out of "Downloads" from a random folder.
        if entry
            .program
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
        {
            return Err(PlatformError::Unsupported(
                "move the app to the Applications folder first, and open it from there".to_owned(),
            ));
        }
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Another file first: a half written one would be worse than none.
        let new = file.with_extension("new");
        std::fs::write(&new, text(entry))?;
        std::fs::rename(&new, file)?;
        Ok(())
    }

    pub fn turn_off(_entry: &StartupEntry, file: &Path) -> Result<(), PlatformError> {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn launch_agent(entry: &StartupEntry) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
  <key>Label</key>
  <string>{id}</string>
  <key>AssociatedBundleIdentifiers</key>
  <array>
    <string>{id}</string>
  </array>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
    <string>{argument}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
",
        id = xml(entry.id),
        program = xml(&entry.program.to_string_lossy()),
        argument = xml(entry.argument),
    )
}

/// The rules of the Desktop Entry Specification for `Exec`: the quotes come first, and then every
/// value of the file has its own escapes.
#[cfg_attr(windows, allow(dead_code))]
fn desktop_file(entry: &StartupEntry) -> String {
    let program = entry.program.to_string_lossy();
    let mut quoted = String::new();
    for c in program.chars() {
        match c {
            '"' | '`' | '$' => quoted.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    format!(
        "[Desktop Entry]
Type=Application
Version=1.0
Name={name}
Exec=\"{quoted}\" {argument}
TryExec={plain}
Terminal=false
X-GNOME-Autostart-enabled=true
",
        name = entry.name,
        argument = entry.argument,
        plain = program.replace('\\', "\\\\"),
    )
}

/// The settings of GNOME and KDE keep the file and change one of these lines.
#[cfg_attr(windows, allow(dead_code))]
fn is_switched_off(desktop_file: &str) -> bool {
    desktop_file.lines().any(|line| {
        let line = line.replace(' ', "").to_ascii_lowercase();
        line == "hidden=true" || line == "x-gnome-autostart-enabled=false"
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn entry(program: &str) -> StartupEntry {
        StartupEntry {
            id: "io.example.program",
            name: "Program",
            program: PathBuf::from(program),
            argument: "--background",
        }
    }

    #[test]
    fn the_path_survives_the_rules_of_a_desktop_file() {
        let text = desktop_file(&entry("/opt/My Apps/100% $HOME \"x\"/run"));
        assert!(
            text.contains(
                "\nExec=\"/opt/My Apps/100%% \\\\$HOME \\\\\"x\\\\\"/run\" --background\n"
            ),
            "{text}"
        );
        assert!(text.contains("\nTryExec=/opt/My Apps/100% $HOME \"x\"/run\n"));
        assert!(!is_switched_off(&text));
        assert!(is_switched_off(&format!("{text}Hidden=true\n")));
        let off = text.replace("enabled=true", "enabled=false");
        assert!(is_switched_off(&off));
    }

    #[test]
    fn a_launch_agent_is_valid_xml() {
        let text = launch_agent(&entry("/Applications/A & B <1>.app/run"));
        assert!(text.contains("<string>/Applications/A &amp; B &lt;1&gt;.app/run</string>"));
        assert!(text.contains("<string>--background</string>"));
    }

    #[test]
    fn an_app_image_starts_the_image_and_not_its_temporary_folder() {
        let image = || Some(PathBuf::from("/home/me/Downdeck.AppImage"));
        let mounted = Some(Path::new("/tmp/.mount_x"));
        let inside = PathBuf::from("/tmp/.mount_x/usr/bin/downdeck");
        assert_eq!(
            image_or_program(inside.clone(), image(), mounted),
            image().unwrap()
        );
        assert_eq!(image_or_program(inside.clone(), None, None), inside);
        let other = PathBuf::from("/usr/bin/downdeck");
        assert_eq!(image_or_program(other.clone(), image(), mounted), other);
    }

    #[cfg(windows)]
    #[test]
    fn windows_entry_goes_on_and_off_and_the_task_manager_counts() {
        use crate::windows::{hkcu_delete_subkey, hkcu_get_string, hkcu_set_string};

        struct Cleanup(String);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for key in ["\\Run", "\\Approved", ""] {
                    let _ = hkcu_delete_subkey(&format!("{}{key}", self.0));
                }
            }
        }
        // Never the real list of the computer that runs the tests.
        let root = format!("Software\\Downdeck.test.{}", std::process::id());
        let _cleanup = Cleanup(root.clone());
        let place = os::Place {
            run: format!("{root}\\Run"),
            approved: format!("{root}\\Approved"),
        };
        let first = entry("C:\\Program Files\\Program\\program.exe");
        assert!(!os::is_on(&first, &place).unwrap());
        os::turn_off(&first, &place).unwrap();
        os::turn_on(&first, &place).unwrap();
        assert!(os::is_on(&first, &place).unwrap());
        assert_eq!(
            hkcu_get_string(&place.run, "Program").unwrap().as_deref(),
            Some("\"C:\\Program Files\\Program\\program.exe\" --background")
        );
        assert!(os::is_current(&first, &place).unwrap());
        assert!(!os::is_current(&entry("D:\\program.exe"), &place).unwrap());

        // A value of another type is not a note of the Task Manager.
        hkcu_set_string(&place.approved, "Program", "x").unwrap();
        assert!(os::is_on(&first, &place).is_err());
        os::turn_on(&first, &place).unwrap();
        assert!(os::is_on(&first, &place).unwrap());

        os::turn_off(&first, &place).unwrap();
        assert!(!os::is_on(&first, &place).unwrap());
        let long = format!("C:\\{}\\program.exe", "x".repeat(260));
        assert!(os::turn_on(&entry(&long), &place).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_written_corrected_and_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("autostart").join("program.desktop");
        let first = entry("/usr/bin/program");
        assert!(!os::is_on(&first, &file).unwrap());
        os::turn_off(&first, &file).unwrap();
        os::turn_on(&first, &file).unwrap();
        assert!(os::is_on(&first, &file).unwrap());
        assert!(os::is_current(&first, &file).unwrap());
        assert!(!os::is_current(&entry("/opt/program"), &file).unwrap());
        os::turn_off(&first, &file).unwrap();
        assert!(!file.exists());
        let random = "/private/var/folders/x/AppTranslocation/1/d/Program.app/program";
        assert!(os::turn_on(&entry(random), &file).is_err());
    }
}
