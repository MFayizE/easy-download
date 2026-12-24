//! What is known about the browsers of this computer: which ones are there, and whether the extension in
//! them has ever reached the host. A registration alone does not say that: it is only a file and, on
//! Windows, a registry value.
//!
//! The host leaves one small file per browser next to its registration. Only the time of its last change
//! counts. Nothing leaves the computer.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::caller::Caller;
use crate::register::BrowserKind;

/// Chrome on Windows can start the host through `cmd.exe`.
const LEVELS: usize = 3;

/// Notes that the extension of a browser has started this host. Best effort: a browser that is not one
/// of [`BrowserKind`] and a host that is not registered leave nothing.
pub fn note_contact(caller: &Caller) {
    let browser = match caller {
        Caller::Firefox => Some(BrowserKind::Firefox),
        Caller::Chromium { .. } => dm_platform::parent_programs(LEVELS)
            .iter()
            .find_map(|program| chromium_browser(program)),
    };
    if let Some(browser) = browser
        && let Ok(host) = std::env::current_exe()
    {
        note(&host, browser);
    }
}

fn note(host: &Path, browser: BrowserKind) {
    if !host.with_file_name("downdeck-native-host.json").is_file() {
        return;
    }
    if let Some(file) = contact_file(host, browser) {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, b"1");
    }
}

/// When the extension of `browser` last started the registered `host`.
#[must_use]
pub fn last_contact(host: &Path, browser: BrowserKind) -> Option<SystemTime> {
    std::fs::metadata(contact_file(host, browser)?)
        .and_then(|meta| meta.modified())
        .ok()
}

/// Forgets the contact when a browser is disconnected.
pub(crate) fn forget_contact(host: &Path, browser: BrowserKind) {
    if let Some(file) = contact_file(host, browser) {
        let _ = std::fs::remove_file(file);
    }
}

/// A portable host lies beside the application, so its files go to the data folder.
fn contact_file(host: &Path, browser: BrowserKind) -> Option<PathBuf> {
    let dir = host.parent()?;
    let name = format!("last-contact-{}", browser.as_str());
    Some(if dir.join(dm_platform::PORTABLE_MARKER_FILE).is_file() {
        dir.join("data").join("native-host").join(name)
    } else {
        dir.join(name)
    })
}

/// The browser that the program at `path` belongs to. Chromium calls its program `chrome.exe` as well.
fn chromium_browser(path: &Path) -> Option<BrowserKind> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    if name.starts_with("msedge") || name.starts_with("microsoft edge") {
        Some(BrowserKind::Edge)
    } else if name.starts_with("brave") {
        Some(BrowserKind::Brave)
    } else if name.starts_with("chromium") {
        Some(BrowserKind::Chromium)
    } else if name.starts_with("chrome") || name.starts_with("google chrome") {
        let chromium = path
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("chromium"));
        Some(if chromium {
            BrowserKind::Chromium
        } else {
            BrowserKind::Chrome
        })
    } else {
        None
    }
}

/// Pages of the extension in the stores. A page is added here only when it exists, together with its ID in
/// [`crate::ids::PRODUCTION_CHROMIUM_IDS`]. Brave and Chromium use the store of Chrome.
const STORE_PAGES: &[(BrowserKind, &str)] = &[];

#[must_use]
pub fn store_page(browser: BrowserKind) -> Option<&'static str> {
    let store = match browser {
        BrowserKind::Brave | BrowserKind::Chromium => BrowserKind::Chrome,
        other => other,
    };
    STORE_PAGES
        .iter()
        .find(|(kind, _)| *kind == store)
        .map(|(_, page)| *page)
}

/// Whether `browser` is in one of the usual places. A copy in another folder is not found, so `false` is
/// a reason to show a browser further down and not to refuse it.
#[must_use]
pub fn is_on_this_computer(browser: BrowserKind, home_dir: &Path) -> bool {
    usual_places(browser, home_dir)
        .iter()
        .any(|place| place.exists())
}

#[cfg(windows)]
fn usual_places(browser: BrowserKind, home_dir: &Path) -> Vec<PathBuf> {
    let program = match browser {
        BrowserKind::Chrome => "Google/Chrome/Application/chrome.exe",
        BrowserKind::Edge => "Microsoft/Edge/Application/msedge.exe",
        BrowserKind::Brave => "BraveSoftware/Brave-Browser/Application/brave.exe",
        BrowserKind::Chromium => "Chromium/Application/chrome.exe",
        BrowserKind::Firefox => "Mozilla Firefox/firefox.exe",
    };
    let local = home_dir.join("AppData").join("Local");
    let mut places: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|root| Path::new(&root).join(program))
        .collect();
    places.push(local.join(program));
    if browser.is_firefox() {
        // The version from the Microsoft Store.
        places.push(local.join("Microsoft/WindowsApps/firefox.exe"));
    }
    places
}

#[cfg(target_os = "macos")]
fn usual_places(browser: BrowserKind, home_dir: &Path) -> Vec<PathBuf> {
    let app = match browser {
        BrowserKind::Chrome => "Google Chrome.app",
        BrowserKind::Edge => "Microsoft Edge.app",
        BrowserKind::Brave => "Brave Browser.app",
        BrowserKind::Chromium => "Chromium.app",
        BrowserKind::Firefox => "Firefox.app",
    };
    vec![
        Path::new("/Applications").join(app),
        home_dir.join("Applications").join(app),
    ]
}

#[cfg(all(unix, not(target_os = "macos")))]
fn usual_places(browser: BrowserKind, home_dir: &Path) -> Vec<PathBuf> {
    let programs: &[&str] = match browser {
        BrowserKind::Chrome => &["google-chrome", "google-chrome-stable"],
        BrowserKind::Edge => &["microsoft-edge", "microsoft-edge-stable"],
        BrowserKind::Brave => &["brave-browser", "brave", "brave-browser-stable"],
        BrowserKind::Chromium => &["chromium", "chromium-browser"],
        BrowserKind::Firefox => &["firefox", "firefox-esr"],
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain([home_dir.join(".local").join("bin")])
        .flat_map(|dir| programs.iter().map(move |program| dir.join(program)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host would refuse the extension of a store page without its ID.
    #[test]
    fn a_store_page_comes_with_its_id() {
        for (browser, page) in STORE_PAGES {
            assert!(page.starts_with("https://"), "{page}");
            assert!(
                browser.is_firefox()
                    || crate::ids::PRODUCTION_CHROMIUM_IDS
                        .iter()
                        .any(|id| page.contains(id)),
                "{page}"
            );
        }
    }

    #[test]
    fn programs_are_matched_to_browsers() {
        for (path, browser) in [
            ("Google/Chrome/Application/chrome.exe", BrowserKind::Chrome),
            ("Chromium/Application/chrome.exe", BrowserKind::Chromium),
            ("Microsoft/Edge/Application/msedge.exe", BrowserKind::Edge),
            ("Brave-Browser/Application/brave.exe", BrowserKind::Brave),
            ("/opt/google/chrome/chrome", BrowserKind::Chrome),
            ("/usr/lib/chromium/chromium", BrowserKind::Chromium),
            (
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                BrowserKind::Chrome,
            ),
            (
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
                BrowserKind::Edge,
            ),
        ] {
            assert_eq!(chromium_browser(Path::new(path)), Some(browser), "{path}");
        }
        for path in ["C:/Windows/System32/cmd.exe", "vivaldi.exe", "cargo", ""] {
            assert_eq!(chromium_browser(Path::new(path)), None, "{path}");
        }
    }

    #[test]
    fn a_contact_is_noted_only_beside_a_registered_host() {
        let tmp = tempfile::TempDir::new().unwrap();
        let host = tmp.path().join("host.exe");
        note(&host, BrowserKind::Edge);
        assert_eq!(last_contact(&host, BrowserKind::Edge), None);

        std::fs::write(tmp.path().join("downdeck-native-host.json"), "{}").unwrap();
        note(&host, BrowserKind::Edge);
        assert!(last_contact(&host, BrowserKind::Edge).is_some());
        assert_eq!(last_contact(&host, BrowserKind::Chrome), None);

        forget_contact(&host, BrowserKind::Edge);
        assert_eq!(last_contact(&host, BrowserKind::Edge), None);
    }

    #[test]
    fn a_portable_host_keeps_its_contacts_in_the_data_folder() {
        let tmp = tempfile::TempDir::new().unwrap();
        for file in [
            dm_platform::PORTABLE_MARKER_FILE,
            "downdeck-native-host.json",
        ] {
            std::fs::write(tmp.path().join(file), "").unwrap();
        }
        note(&tmp.path().join("host.exe"), BrowserKind::Firefox);
        assert!(
            tmp.path()
                .join("data/native-host/last-contact-firefox")
                .is_file()
        );
    }
}
