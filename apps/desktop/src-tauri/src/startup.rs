//! "Start with the computer": the entry in the system that starts Downdeck in the tray when the user
//! signs in. The portable version has none, because it leaves nothing on the computer.

use dm_platform::PlatformError;
use dm_platform::startup::{StartupEntry, this_program};
use serde::Serialize;

use crate::window::BACKGROUND_FLAG;

/// The identifier and the name of the product. The uninstaller for Windows, which Tauri makes, removes
/// the entry with the name of the product.
const ID: &str = "io.github.mfayize.downdeck";
const NAME: &str = "Downdeck";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupView {
    pub available: bool,
    pub on: bool,
}

const PORTABLE: StartupView = StartupView {
    available: false,
    on: false,
};

fn entry() -> Result<StartupEntry, PlatformError> {
    Ok(StartupEntry {
        id: ID,
        name: NAME,
        program: this_program()?,
        argument: BACKGROUND_FLAG,
    })
}

#[must_use]
pub fn view(portable: bool) -> StartupView {
    if portable {
        return PORTABLE;
    }
    StartupView {
        available: true,
        on: entry().and_then(|entry| entry.is_on()).unwrap_or(false),
    }
}

/// # Errors
/// A text for the user when the system did not take the change.
pub fn set(portable: bool, on: bool) -> Result<StartupView, String> {
    if portable {
        return Err("The portable version cannot start with the computer.".to_owned());
    }
    let changed = entry().and_then(|entry| {
        if on {
            entry.turn_on()
        } else {
            entry.turn_off()
        }
    });
    match changed {
        Ok(()) => Ok(view(false)),
        Err(PlatformError::Unsupported(why) | PlatformError::InvalidInput(why)) => {
            Err(format!("Downdeck cannot start with the computer: {why}."))
        }
        Err(_) => Err("The system did not take the change.".to_owned()),
    }
}

/// After an update the program can be at another place, for example with an `AppImage`. A build of a
/// developer leaves the entry of the installed application alone.
pub fn keep_current() {
    if !cfg!(debug_assertions) {
        let _ = entry().and_then(|entry| entry.keep_current());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_has_the_names_of_the_product() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["productName"], NAME);
        assert_eq!(config["identifier"], ID);
        assert_eq!(entry().unwrap().argument, "--background");
    }

    #[test]
    fn the_portable_version_never_touches_the_computer() {
        assert_eq!(view(true), PORTABLE);
        assert!(set(true, true).is_err());
        assert!(set(true, false).is_err());
    }
}
