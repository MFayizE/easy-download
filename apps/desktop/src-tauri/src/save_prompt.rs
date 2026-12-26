//! Asks where to save the downloads that come from the browser. They already load meanwhile, and
//! the daemon moves each file to the chosen place at its end.

use std::sync::Mutex;

use dm_protocol::Redacted;
use dm_protocol::v1::{
    DownloadDetail, DownloadState, DownloadSummary, ExtractDownloadRequest, MediaRecipe,
    RelinkRequest,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::bridge::DiscreteEventView;
use crate::commands::{CommandError, FolderChoice, with_client};
use crate::state::AppState;
use crate::ui_state::ThemePref;
use crate::validate::{validate_display_path, validate_download_id, validate_filename};

/// Tells the window that its list has changed.
pub const CHANGED_EVENT: &str = "save-prompt-changed";

#[derive(Default)]
struct Lists {
    open: Vec<String>,
    picked: Option<String>,
    recent: Vec<String>,
}

#[derive(Default)]
pub struct SavePrompt {
    lists: Mutex<Lists>,
}

impl SavePrompt {
    fn with<T: Default>(&self, change: impl FnOnce(&mut Lists) -> T) -> T {
        self.lists
            .lock()
            .map(|mut l| change(&mut l))
            .unwrap_or_default()
    }

    pub fn open_ids(&self) -> Vec<String> {
        self.with(|lists| lists.open.clone())
    }

    fn add(&self, id: &str) {
        self.with(|lists| lists.open.push(id.to_owned()));
    }

    /// `true` when it was the last one.
    fn remove(&self, id: &str) -> bool {
        self.with(|lists| {
            let before = lists.open.len();
            lists.open.retain(|open| open != id);
            before > 0 && lists.open.is_empty()
        })
    }

    /// Empties the list and returns what was in it.
    pub fn clear(&self) -> Vec<String> {
        self.with(|lists| {
            lists.picked = None;
            std::mem::take(&mut lists.open)
        })
    }

    fn folder(&self, choice: FolderChoice) -> Result<String, CommandError> {
        let folder = self.with(|lists| match choice {
            FolderChoice::Picked => lists.picked.clone(),
            FolderChoice::Recent(place) => lists.recent.get(place).cloned(),
        });
        let folder = folder.ok_or_else(|| invalid("This folder is no longer offered."))?;
        validate_display_path(&folder).map_err(CommandError::from)
    }
}

fn invalid(message: &str) -> CommandError {
    CommandError::Validation {
        message: message.to_owned(),
    }
}

/// Asks about this download.
pub fn open<R: Runtime>(app: &AppHandle<R>, download: &DownloadDetail) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    state.save_prompt.add(&download.summary.id);
    let _ = app.emit(CHANGED_EVENT, ());
    let archive = is_archive(&download.summary.filename);
    if crate::window::create_save_window(app, archive).is_err() {
        crate::progress_window::follow(app, state.save_prompt.clear());
    }
}

/// Whether the window offers to extract this file (`isArchive` in the web part).
fn is_archive(name: &str) -> bool {
    const ENDS: [&str; 12] = [
        ".zip", ".7z", ".rar", ".tar", ".tgz", ".tbz2", ".tzst", ".txz", ".tar.gz", ".tar.bz2",
        ".tar.zst", ".tar.xz",
    ];
    let name = name.to_ascii_lowercase();
    ENDS.iter().any(|end| name.ends_with(end)) || name.contains(".7z.")
}

pub fn forget<R: Runtime>(app: &AppHandle<R>, id: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.save_prompt.remove(id) {
        crate::window::destroy_save_window(app);
    } else {
        let _ = app.emit(CHANGED_EVENT, ());
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveItemView {
    pub id: String,
    pub filename: String,
    pub site: String,
    pub folder: String,
    pub state: DownloadState,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

impl From<DownloadSummary> for SaveItemView {
    fn from(summary: DownloadSummary) -> Self {
        Self {
            site: url::Url::parse(&summary.original_url)
                .ok()
                .and_then(|url| url.host_str().map(str::to_owned))
                .unwrap_or_default(),
            id: summary.id,
            filename: summary.filename,
            folder: summary.dest_dir,
            state: summary.state,
            downloaded_bytes: summary.downloaded_bytes,
            total_bytes: summary.total_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavePromptView {
    pub items: Vec<SaveItemView>,
    pub recent_folders: Vec<String>,
    /// Archives are extracted if nothing else is chosen.
    pub auto_extract: bool,
    pub theme: ThemePref,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SaveItemArgs {
    pub id: String,
    pub filename: String,
    /// The choice for an archive. Absent: as the settings say.
    pub extract: Option<bool>,
    #[serde(default, with = "dm_protocol::redacted::wire_secret_opt")]
    pub password: Option<Redacted<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FinishSaveArgs {
    pub items: Vec<SaveItemArgs>,
    /// Absent: each file stays in the folder it already has.
    pub folder: Option<FolderChoice>,
    #[serde(default)]
    pub stop_asking: bool,
}

async fn look_up(state: &AppState, id: &str) -> Result<DownloadSummary, CommandError> {
    let download = with_client(
        &state.supervisor,
        |c| async move { c.get_download(id).await },
    );
    Ok(download.await?.summary)
}

/// What the window shows. Downloads that are gone meanwhile leave the list.
pub async fn view(state: &AppState) -> Result<SavePromptView, CommandError> {
    let mut items = Vec::new();
    for id in state.save_prompt.open_ids() {
        match look_up(state, &id).await {
            Ok(summary) => items.push(summary.into()),
            Err(CommandError::Api { status: 404, .. }) => {
                state.save_prompt.remove(&id);
            }
            Err(error) => return Err(error),
        }
    }
    let recent_folders = with_client(
        &state.supervisor,
        |c| async move { c.recent_folders().await },
    )
    .await
    .unwrap_or_default();
    let settings = with_client(&state.supervisor, |c| async move {
        c.get_postproc_settings().await
    });
    let auto_extract = settings.await.is_ok_and(|view| view.settings.auto_extract);
    state
        .save_prompt
        .with(|lists| lists.recent.clone_from(&recent_folders));
    Ok(SavePromptView {
        items,
        recent_folders,
        auto_extract,
        theme: state.ui.preferences().theme,
    })
}

pub fn picked(state: &AppState, folder: &str) {
    state
        .save_prompt
        .with(|lists| lists.picked = Some(folder.to_owned()));
}

/// Closes the window when nothing is left to ask. A download may have come meanwhile.
pub fn close_if_done<R: Runtime>(app: &AppHandle<R>) {
    let done = app
        .try_state::<AppState>()
        .is_none_or(|state| state.save_prompt.open_ids().is_empty());
    if done {
        crate::window::destroy_save_window(app);
    } else {
        let _ = app.emit(CHANGED_EVENT, ());
    }
}

/// Gives each file its name and folder.
pub async fn finish(state: &AppState, args: FinishSaveArgs) -> Result<(), CommandError> {
    let folder = args
        .folder
        .map(|choice| state.save_prompt.folder(choice))
        .transpose()?;
    let open = state.save_prompt.open_ids();
    for item in args.items {
        let id = validate_download_id(&item.id)?;
        if !open.iter().any(|known| known == id) {
            continue;
        }
        let now = look_up(state, id).await?;
        let renamed = item.filename.trim() != now.filename;
        if folder.is_some() || renamed {
            let name = if renamed {
                validate_filename(&item.filename)?
            } else {
                now.filename
            };
            let request = RelinkRequest {
                new_path: join(folder.as_deref().unwrap_or(&now.dest_dir), &name),
                verify_blake3: false,
                move_file: true,
            };
            with_client(&state.supervisor, |c| async move {
                c.relink(id, &request).await
            })
            .await?;
        }
        if let Some(wanted) = item.extract {
            let request = ExtractDownloadRequest {
                password: item.password,
                media: (!wanted).then_some(MediaRecipe::Stop),
                background: true,
                ..ExtractDownloadRequest::default()
            };
            let answer = with_client(&state.supervisor, |c| async move {
                c.extract_download(id, &request).await
            });
            match answer.await {
                // The settings had it extracted already, or a check refused the file. The list
                // says so.
                Ok(_) | Err(CommandError::Api { status: 409, .. }) => {}
                Err(error) => return Err(error),
            }
        }
        state.save_prompt.remove(id);
    }
    if args.stop_asking {
        state.ui.set_asks_where_to_save(false);
        let _ = state.ui.persist();
    }
    Ok(())
}

/// Removes the downloads and what they have loaded. The user never took them, so nothing of them
/// stays in the list either. A file that is complete already goes to the recycle bin; where there
/// is none, it is deleted only `for_good`.
pub async fn discard<R: Runtime>(
    app: &AppHandle<R>,
    state: &AppState,
    ids: &[String],
    for_good: bool,
) -> Result<(), CommandError> {
    for id in ids {
        match remove_untaken(state, id, for_good).await {
            // Gone already: the browser took it back.
            Ok(()) | Err(CommandError::Api { status: 404, .. }) => {}
            Err(error) => return Err(error),
        }
        state.save_prompt.remove(id);
        let gone = DiscreteEventView::Removed { id: id.clone() };
        let _ = app.emit("download-event", gone);
    }
    Ok(())
}

async fn remove_untaken(state: &AppState, id: &str, for_good: bool) -> Result<(), CommandError> {
    if look_up(state, id).await?.state == DownloadState::Completed {
        let trashed = with_client(
            &state.supervisor,
            |c| async move { c.trash_download(id).await },
        );
        match trashed.await {
            Err(CommandError::Api { status: 422, .. }) if for_good => {}
            other => return other,
        }
    }
    with_client(&state.supervisor, |c| async move {
        c.delete_download(id, true).await
    })
    .await
}

/// The close button of the window means the same as "Cancel download". If the daemon does not do
/// it, the window for the progress shows that the downloads go on.
pub fn refuse<R: Runtime>(app: &AppHandle<R>) {
    // At once: when the window is gone, what is still in the list goes on.
    let ids = app
        .try_state::<AppState>()
        .map(|state| state.save_prompt.clear());
    let ids = ids.unwrap_or_default();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        if discard(&app, &state, &ids, false).await.is_err() {
            crate::progress_window::follow(&app, ids);
        }
    });
}

/// Not `Path::join`: a name like `D:x` would replace the folder.
fn join(folder: &str, name: &str) -> String {
    let folder = folder.trim_end_matches(['/', std::path::MAIN_SEPARATOR]);
    format!("{folder}{}{name}", std::path::MAIN_SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_download_closes_the_window() {
        let prompt = SavePrompt::default();
        assert!(!prompt.remove("x"), "it was not open");
        prompt.add("a");
        prompt.add("b");
        assert!(!prompt.remove("a"));
        assert!(prompt.remove("b"));
        assert!(!prompt.remove("b"));

        prompt.add("c");
        assert_eq!(prompt.clear(), ["c"], "the progress window goes on with it");
        assert_eq!(prompt.open_ids(), [""; 0]);
    }

    #[test]
    fn a_name_cannot_leave_the_folder() {
        for bad in ["", ".", "..", "a/b", r"..\b", "D:x", "a\nb"] {
            assert!(validate_filename(bad).is_err(), "{bad:?}");
        }
        assert!(validate_filename("Holiday (1).mp4").is_ok());
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(join("folder", "D:x"), format!("folder{sep}D:x"));
        assert_eq!(join(&format!("folder{sep}"), "a"), format!("folder{sep}a"));
    }

    #[test]
    fn only_offered_folders_can_be_chosen() {
        let prompt = SavePrompt::default();
        assert!(prompt.folder(FolderChoice::Picked).is_err());
        assert!(prompt.folder(FolderChoice::Recent(0)).is_err());
        let here = std::env::temp_dir().to_string_lossy().into_owned();
        prompt.with(|l| l.recent = vec![here.clone()]);
        assert_eq!(prompt.folder(FolderChoice::Recent(0)).ok(), Some(here));
        let path = r#"{"items":[],"folder":"C:/Windows"}"#;
        assert!(serde_json::from_str::<FinishSaveArgs>(path).is_err());
    }
}
