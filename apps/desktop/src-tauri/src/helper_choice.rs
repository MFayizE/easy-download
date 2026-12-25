//! Which of the free helper programs the user agreed to in the Windows installer. The other
//! installers cannot ask. The start screen of the main window does (`StartScreen.svelte`).

use crate::ui_state::UiStore;

/// Written by `windows/installer-hooks.nsh`. The two parts before the last are the publisher and
/// the product name in `tauri.conf.json`.
#[cfg(windows)]
const CHOICE_KEY: &str = r"Software\Downdeck Contributors\Downdeck\Helpers";

/// Moves the choice from the registry to the settings of the application. The main window loads
/// the programs as soon as the daemon answers. The key goes only when the choice is saved.
#[cfg(windows)]
pub fn take_installer_choice(ui: &UiStore) {
    if let Ok(Some(names)) = dm_platform::hkcu_get_default_string(CHOICE_KEY)
        && ui.accept_helper_choice(&names).is_ok()
    {
        let _ = dm_platform::hkcu_delete_subkey(CHOICE_KEY);
    }
}

#[cfg(not(windows))]
pub fn take_installer_choice(_ui: &UiStore) {}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_key_and_the_names_are_the_ones_of_the_installer() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("json");
        let text = |v: &serde_json::Value| v.as_str().expect("text").to_owned();
        assert_eq!(
            CHOICE_KEY,
            format!(
                r"Software\{}\{}\Helpers",
                text(&conf["bundle"]["publisher"]),
                text(&conf["productName"])
            )
        );
        assert_eq!(
            text(&conf["bundle"]["windows"]["nsis"]["installerHooks"]),
            "windows/installer-hooks.nsh"
        );

        let hooks = include_str!("../windows/installer-hooks.nsh");
        assert!(hooks.contains(r#"WriteRegStr HKCU "${MANUPRODUCTKEY}\Helpers" "" $1"#));
        assert!(hooks.contains(dm_platform::WINDOWS_DATA_DIR_NAME));
        let dir = tempfile::tempdir().expect("dir");
        let ui = UiStore::load(dir.path().join("ui-state.json"));
        for (choice, wanted) in [
            ("yt-dlp deno", vec!["yt-dlp", "deno"]),
            (" ffmpeg", vec!["ffmpeg"]),
            ("", vec![]),
        ] {
            assert!(choice.is_empty() || hooks.contains(&format!("{choice}\"")));
            ui.accept_helper_choice(choice).expect("saved");
            assert_eq!(ui.preferences().helpers_wanted, wanted);
        }
    }
}
